#pragma once
#include <QMutex>
#include <algorithm>
#include <array>
#include <cstdlib>
#include <gst/gst.h>
#include <numeric>

// Match slow devices to the recent speaker mix before WebRTC fine alignment
class Echo {
  // Store 10 ms frames and compare 200 ms of audio at 1 ms resolution
  static constexpr int window = 20, bins = 10, maxLag = 180;
  static constexpr int history = maxLag + 2 * window;
  using Stereo = std::array<gint16, 960>;
  using Signature = std::array<float, bins>;
  QMutex lock;
  std::array<Stereo, history> samples{};
  std::array<Signature, history> render{};
  std::array<float, history * bins> search{};
  std::array<float, window * bins> mic{};
  gint64 written = 0, cursor = -1, lastWrite = 0;
  float speakerMean = 0, micMean = 0;
  int frames = 0, delay = 0, candidate = -1, late = 0;
  unsigned blocks = 0, skipped = 0, repeated = 0, missing = 0;

  static Signature signature(const gint16 *data, int channels, float &mean) {
    Signature result;
    // Average before downsampling so fractional delays still correlate
    for (auto &value : result) {
      const auto sum = std::accumulate(data, data + 48 * channels, 0);
      value = float(sum) / channels - mean;
      mean += value * 0.5f;
      data += 48 * channels;
    }
    return result;
  }

  void match() {
    const auto energy =
        std::inner_product(mic.begin(), mic.end(), mic.begin(), 0.0);
    if (energy == 0) {
      candidate = -1;
      return;
    }
    double best = 0.4 * 0.4;
    int lag = -1;
    for (int i = 0; i <= maxLag * bins; ++i) {
      const auto *p = search.data() + (history - window) * bins - i;
      const auto dot = std::inner_product(mic.begin(), mic.end(), p, 0.0);
      const auto power = std::inner_product(p, p + mic.size(), p, 0.0);
      if (dot * dot > best * energy * power) {
        best = dot * dot / (energy * power);
        lag = i / bins;
      }
    }
    // Require two consistent matches and leave a few blocks for WebRTC
    if (lag >= 0 && candidate >= 0 && std::abs(lag - candidate) <= 2 &&
        (lag < delay + 2 || lag > delay + 12))
      delay = std::max(0, lag - 5);
    candidate = lag;
  }

public:
  bool trace = false;

  void record(GstBuffer *buffer) {
    Stereo block{};
    if (!GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_GAP) &&
        gst_buffer_extract(buffer, 0, block.data(), sizeof block) !=
            sizeof block)
      return;
    QMutexLocker guard(&lock);
    samples[written % history] = block;
    render[written % history] = signature(block.data(), 2, speakerMean);
    lastWrite = g_get_monotonic_time();
    ++written;
  }

  GstPadProbeReturn reference(GstPadProbeInfo *info) {
    auto *input = GST_PAD_PROBE_INFO_BUFFER(info);
    Stereo block{};
    const auto size = gst_buffer_get_size(input);
    const int channels = size == sizeof block ? 2 : 1;
    if (size != 480 * channels * sizeof(gint16) ||
        gst_buffer_extract(input, 0, block.data(), size) != size)
      return GST_PAD_PROBE_DROP;
    const bool discont = GST_BUFFER_FLAG_IS_SET(input, GST_BUFFER_FLAG_DISCONT);
    if (discont) {
      // Discard the partial correlation window but keep the learned delay
      frames = 0;
      micMean = 0;
      candidate = -1;
    }
    const auto key = signature(block.data(), channels, micMean);
    std::copy(key.begin(), key.end(), mic.begin() + frames * bins);
    ++frames;
    const auto expected = cursor - delay;
    const auto before = delay;
    {
      QMutexLocker guard(&lock);
      const bool live =
          written && g_get_monotonic_time() - lastWrite < window * 10000;
      if (!live) {
        candidate = -1;
        cursor = -1;
        delay = frames = 0;
      }
      // Only a sustained backlog indicates lost capture frames
      const auto backlog = written - 1 - cursor;
      late = backlog > 4 ? late + 1 : 0;
      if (cursor < 0 || backlog > window || late == window) {
        cursor = written - 1;
        late = 0;
      }
      if (cursor >= written) {
        // A late render callback must not repeat an older reference frame
        if (delay > 0)
          --delay;
        cursor = written - 1;
      }
      if (frames == window) {
        for (int i = 0; i < history; ++i) {
          auto &part = render[(cursor + 1 + i) % history];
          std::copy(part.begin(), part.end(), search.begin() + i * bins);
        }
      }
      const auto position = cursor++ - delay;
      if (trace) {
        if (!live || position < 0)
          ++missing;
        else if (position > expected && expected >= 0)
          skipped += position - expected;
        else if (position < expected)
          ++repeated;
      }
      if (live && position >= 0 && position < written)
        block = samples[position % history];
      else
        block.fill(0);
    }
    if (frames == window) {
      frames = 0;
      match();
    }
    if (trace) {
      if (blocks % 100 == 99 || before != delay || discont)
        g_print("AEC ref block=%u lag_ms=%d shift_ms=%d->%d skipped=%u "
                "repeated=%u missing=%u%s\n",
                blocks, candidate < 0 ? -1 : candidate * 10, before * 10,
                delay * 10, skipped, repeated, missing,
                discont ? " DISCONT" : "");
      ++blocks;
    }
    if (channels == 1)
      for (int i = 0; i < 480; ++i)
        block[i] = (int(block[2 * i]) + block[2 * i + 1]) / 2;
    auto *out = gst_buffer_new_memdup(block.data(), size);
    GST_BUFFER_PTS(out) = GST_BUFFER_PTS(input);
    GST_BUFFER_DURATION(out) = GST_BUFFER_DURATION(input);
    GST_PAD_PROBE_INFO_DATA(info) = out;
    gst_buffer_unref(input);
    return GST_PAD_PROBE_OK;
  }
};
