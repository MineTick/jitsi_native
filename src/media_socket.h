#pragma once
#include <cstddef>
#include <gst/gst.h>
#include <linux/sockios.h>
#include <linux/tcp.h>
#include <netinet/in.h>
#include <nice/agent.h>
#include <sys/ioctl.h>
#include <sys/socket.h>

struct TcpFeedback {
  tcp_info previous{};
  gint64 since = 0;
  int blocked = 0, lossy = 0, clean = 0;
  int ackedKbps = -1, retries = 0;
  bool stalled = false, fast = false;

  void sample(const tcp_info &info, gint64 now, gint64 blockedUs, int extra) {
    const auto elapsed = now - since;
    if (!since || elapsed < 750000 || elapsed > 1500000 ||
        info.tcpi_bytes_sent < previous.tcpi_bytes_sent ||
        info.tcpi_bytes_retrans < previous.tcpi_bytes_retrans ||
        info.tcpi_bytes_acked < previous.tcpi_bytes_acked) {
      *this = {};
      previous = info;
      since = now;
      return;
    }
    const auto sent = info.tcpi_bytes_sent - previous.tcpi_bytes_sent;
    const auto repeated = info.tcpi_bytes_retrans - previous.tcpi_bytes_retrans;
    const auto acked = info.tcpi_bytes_acked - previous.tcpi_bytes_acked;
    previous = info;
    since = now;
    ackedKbps = acked * 8000 / elapsed;
    retries = sent ? repeated * 100 / sent : 0;

    stalled = false;
    if (blockedUs && sent >= 4096) {
      lossy += retries >= 5;
      ++blocked;
      stalled = (blockedUs >= 3 * G_USEC_PER_SEC && lossy >= 3) ||
                (blocked == 6 && lossy >= 4);
      if (stalled || blocked == 6)
        blocked = lossy = 0;
    } else {
      blocked = lossy = 0;
    }
    // Reserve 20% of the ACK delivery estimate for variation between frames
    const auto demand = acked * 8 * G_USEC_PER_SEC / elapsed;
    if (!blockedUs && !repeated && acked >= 16384 && extra > 0 &&
        info.tcpi_delivery_rate * 8 * 4 / 5 >= demand + extra)
      ++clean;
    else
      clean = 0;
    fast = clean >= 3;
  }
};

// The capture thread must not take the ICE agent lock
struct MediaSocket {
  GWeakRef socket;
  TcpFeedback feedback;

  MediaSocket() { g_weak_ref_init(&socket, nullptr); }
  ~MediaSocket() { g_weak_ref_clear(&socket); }

  static int pending(GSocket *s) {
    int bytes = 0;
    if (!s || g_socket_is_closed(s) ||
        ioctl(g_socket_get_fd(s), SIOCOUTQNSD, &bytes) != 0)
      return -1;
    return bytes;
  }

  int unsent() {
    g_autoptr(GSocket) s = static_cast<GSocket *>(g_weak_ref_get(&socket));
    return pending(s);
  }

  int refresh(GstBin *rtc, gint64 blockedUs = 0, int extra = 0) {
    g_autoptr(GSocket) old = static_cast<GSocket *>(g_weak_ref_get(&socket));
    g_autoptr(GstIterator) it =
        gst_bin_iterate_all_by_element_factory_name(rtc, "nicesink");
    GValue item = G_VALUE_INIT;
    int largest = -1;
    while (gst_iterator_next(it, &item) == GST_ITERATOR_OK) {
      g_autoptr(GObject) agent = nullptr;
      guint stream = 0, component = 0;
      g_object_get(g_value_get_object(&item), "agent", &agent, "stream",
                   &stream, "component", &component, nullptr);
      g_value_unset(&item);
      if (!agent || !stream || !component)
        continue;
      g_autoptr(GPtrArray) sockets =
          nice_agent_get_sockets(NICE_AGENT(agent), stream, component);
      for (guint i = 0; sockets && i < sockets->len; ++i) {
        auto *s = G_SOCKET(sockets->pdata[i]);
        if (g_socket_get_socket_type(s) != G_SOCKET_TYPE_STREAM)
          continue;
        const int bytes = pending(s);
        if (bytes > largest) {
          largest = bytes;
          g_weak_ref_set(&socket, s);
        }
      }
    }
    if (largest < 0)
      g_weak_ref_set(&socket, nullptr);
    g_autoptr(GSocket) s = static_cast<GSocket *>(g_weak_ref_get(&socket));
    tcp_info info{};
    socklen_t len = sizeof(info);
    if (old != s)
      feedback = {};
    if (s && !g_socket_is_closed(s) &&
        getsockopt(g_socket_get_fd(s), IPPROTO_TCP, TCP_INFO, &info, &len) ==
            0 &&
        len >= offsetof(tcp_info, tcpi_bytes_retrans) +
                   sizeof(info.tcpi_bytes_retrans))
      feedback.sample(info, g_get_monotonic_time(), blockedUs,
                      largest ? 0 : extra);
    else
      feedback = {};
    return largest;
  }
};
