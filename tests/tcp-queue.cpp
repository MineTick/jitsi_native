#include "../src/media_socket.h"
#include <cassert>
#include <cstdio>

static void checkFeedback() {
  TcpFeedback feedback;
  tcp_info info{};
  gint64 now = G_USEC_PER_SEC;
  auto tick = [&](gint64 blockedUs, int retries) {
    info.tcpi_bytes_sent += 35000;
    info.tcpi_bytes_retrans += retries;
    info.tcpi_bytes_acked += 35000 - retries;
    feedback.sample(info, now, blockedUs, 150000);
    now += G_USEC_PER_SEC;
  };
  tick(false, 0);
  for (int i = 0; i < 5; ++i) {
    tick(100000, 5250);
    assert(!feedback.stalled);
  }
  assert(feedback.ackedKbps == 238 && feedback.retries == 15);
  tick(false, 0);
  for (int i = 0; i < 6; ++i) {
    tick(100000, 0);
    assert(!feedback.stalled);
  }
  for (int i = 0; i < 6; ++i) {
    tick(100000, i % 3 ? 5250 : 0);
    assert(feedback.stalled == (i == 5));
  }
  info.tcpi_delivery_rate = 50000;
  for (int i = 0; i < 4; ++i)
    tick(false, 0);
  assert(!feedback.fast);
  info.tcpi_delivery_rate = 100000;
  for (int i = 0; i < 3; ++i) {
    tick(false, 0);
    assert(feedback.fast == (i == 2));
  }
  tick(false, 1);
  assert(!feedback.fast);
  now += 4 * G_USEC_PER_SEC;
  tick(100000, 5250);
  assert(!feedback.stalled && feedback.ackedKbps == -1);
  for (int i = 1; i <= 3; ++i) {
    tick(i * G_USEC_PER_SEC, 5250);
    assert(feedback.stalled == (i == 3));
  }
}

int main() {
  checkFeedback();
  gst_init(nullptr, nullptr);
  g_autoptr(GSocket) listener =
      g_socket_new(G_SOCKET_FAMILY_IPV4, G_SOCKET_TYPE_STREAM,
                   G_SOCKET_PROTOCOL_TCP, nullptr);
  g_autoptr(GSocketAddress) loop =
      g_inet_socket_address_new_from_string("127.0.0.1", 0);
  if (!listener || !g_socket_bind(listener, loop, TRUE, nullptr) ||
      !g_socket_listen(listener, nullptr))
    return 1;
  g_socket_set_blocking(listener, FALSE);
  g_autoptr(GSocketAddress) address =
      g_socket_get_local_address(listener, nullptr);
  auto port = g_inet_socket_address_get_port(G_INET_SOCKET_ADDRESS(address));
  auto *agent = nice_agent_new(nullptr, NICE_COMPATIBILITY_RFC5245);
  g_object_set(agent, "ice-tcp", FALSE, "force-relay", TRUE, nullptr);
  NiceAddress local;
  nice_address_init(&local);
  nice_address_set_from_string(&local, "127.0.0.1");
  if (!nice_agent_add_local_address(agent, &local))
    return 2;
  const auto stream = nice_agent_add_stream(agent, 1);
  g_autoptr(GstElement) rtc = gst_bin_new(nullptr);
  auto *sink = gst_element_factory_make("nicesink", nullptr);
  if (!sink)
    return 3;
  g_object_set(sink, "agent", agent, "stream", stream, "component", 1u,
               nullptr);
  gst_bin_add(GST_BIN(rtc), sink);
  if (!nice_agent_set_relay_info(agent, stream, 1, "127.0.0.1", port, "test",
                                 "test", NICE_RELAY_TYPE_TURN_TCP) ||
      !nice_agent_gather_candidates(agent, stream))
    return 4;
  g_autoptr(GSocket) server = nullptr;
  for (int i = 0; i < 100 && !server; ++i) {
    g_main_context_iteration(nullptr, FALSE);
    server = g_socket_accept(listener, nullptr, nullptr);
    g_usleep(10000);
  }
  if (!server)
    return 5;
  g_socket_set_blocking(server, FALSE);
  MediaSocket queue;
  if (queue.refresh(GST_BIN(rtc)) < 0)
    return 6;
  g_autoptr(GPtrArray) sockets = nice_agent_get_sockets(agent, stream, 1);
  char data[65536]{};
  for (guint i = 0; sockets && i < sockets->len; ++i) {
    auto *s = G_SOCKET(sockets->pdata[i]);
    if (g_socket_get_socket_type(s) != G_SOCKET_TYPE_STREAM)
      continue;
    g_socket_set_blocking(s, FALSE);
    for (int j = 0; j < 20; ++j)
      if (g_socket_send(s, data, sizeof data, nullptr, nullptr) <= 0)
        break;
  }
  const int blocked = queue.refresh(GST_BIN(rtc));
  if (blocked < 100000 || queue.unsent() < 100000)
    return 7;
  for (int i = 0; i < 500 && queue.unsent() > 0; ++i) {
    if (g_socket_receive(server, data, sizeof data, nullptr, nullptr) <= 0)
      g_usleep(2000);
  }
  if (queue.unsent() != 0)
    return 8;
  g_usleep(G_USEC_PER_SEC);
  queue.refresh(GST_BIN(rtc));
  assert(queue.feedback.ackedKbps > 0);
  gst_bin_remove(GST_BIN(rtc), sink);
  if (queue.refresh(GST_BIN(rtc)) != -1 || queue.unsent() != -1)
    return 9;
  assert(queue.feedback.ackedKbps == -1);
  nice_agent_remove_stream(agent, stream);
  g_object_unref(agent);
  std::printf("TCP loopback: %d bytes queued, drained, detached\n", blocked);
}
