#pragma once
#include <QMutex>
#include <algorithm>
#include <array>
#include <cstdlib>
#include <gst/gst.h>
#include <numeric>

// Match slow devices to the recent speaker mix before WebRTC fine alignment
class Echo {
  // Match 20 ms at 4 kHz, verify delay changes over 200 ms
  static constexpr int window = 20, bins = 40, maxLag = 180, maxBacklog = 20;
  static constexpr int history = maxLag + window + maxBacklog;
  using Stereo = std::array<gint16, 960>;
  using Signature = std::array<float, bins>;
  QMutex lock;
  std::array<Stereo, history> samples{};
  std::array<Signature, history> render{};
  std::array<float, history * bins> search{};
  std::array<float, window * bins> mic{};
  gint64 written = 0, cursor = -1, lastWrite = 0;
  float speakerMean = 0, micMean = 0;
  float gain = 1, target = 1;
  int delay = 0, candidate = -1, late = 0;
  unsigned blocks = 0, skipped = 0, repeated = 0, missing = 0;

  static Signature signature(const gint16 *data, int channels, float &mean) {
    Signature result;
    // Average before downsampling so fractional delays still correlate
    const auto count = (480 / bins) * channels;
    for (auto &value : result) {
      const auto sum = std::accumulate(data, data + count, 0);
      value = float(sum) / count - mean;
      mean += value * 0.3f;
      data += count;
    }
    return result;
  }

  int findLag(int n, float &best) const {
    const auto start = mic.end() - n;
    const auto energy = std::inner_product(start, mic.end(), start, 0.f);
    // Dither and the decaying DC estimate must not reset the delay in silence
    const float floor = 16 * 16 * n;
    if (energy < floor)
      return -1;
    int lag = -1;
    double power = std::inner_product(search.end() - n, search.end(),
                                      search.end() - n, 0.);
    for (int i = 0; i <= maxLag * bins; ++i) {
      const auto p = search.end() - n - i;
      if (i)
        power += double(p[0] * p[0]) - double(p[n] * p[n]);
      if (power < floor || energy > 4 * power)
        continue;
      const auto dot = std::inner_product(start, mic.end(), p, 0.f);
      if (dot * dot > best * energy * power) {
        best = dot * dot / (energy * power);
        lag = i;
      }
    }
    return lag;
  }

  void match() {
    float best = 0.6f * 0.6f;
    const int lag = findLag(2 * bins, best);
    if (lag >= 0) {
      const auto p = search.end() - mic.size() - lag;
      const auto dot = std::inner_product(mic.begin(), mic.end(), p, 0.f);
      const auto a =
          std::inner_product(mic.begin(), mic.end(), mic.begin(), 0.f);
      const auto b = std::inner_product(p, p + mic.size(), p, 0.f);
      const bool stable = dot * dot > 0.4f * a * b;
      const bool consecutive = candidate >= 0 && std::abs(lag - candidate) <= 2;
      // Keep 40-50 ms for WebRTC, with 2.5 ms of hysteresis at each edge
      constexpr int lead = 4;
      const int offset = lag - (delay + lead) * bins;
      if (stable && consecutive &&
          (offset < -bins / 4 || offset > bins + bins / 4))
        delay = std::max(0, lag / bins - lead);
      // Leave independent speech at full gain while WebRTC adapts
      if (stable || consecutive)
        target = std::clamp((0.7f - best) * 5, 0.03f, 1.f);
      // A brief drop in correlation can leak one block of a continuing echo
      if (stable && consecutive && best > 0.5f)
        target = std::min(target, gain + 0.1f);
    }
    // A delay jump splits the window, so recheck the newest frame
    // without the first six bins while the DC estimate settles
    if (gain < 0.1f && target > gain) {
      float recent = 0.45f;
      if (best > 0.5f || findLag(bins - 6, recent) >= 0)
        target = std::min(target, gain + 0.02f);
    }
    candidate = lag;
  }

public:
  bool trace = false;

  void suppress(GstBuffer *buffer) {
    if (gain == 1 && target == 1)
      return;
    const auto size = gst_buffer_get_size(buffer);
    const int channels = size == sizeof(Stereo) ? 2 : 1;
    GstMapInfo map;
    if (size != 480 * channels * sizeof(gint16) ||
        !gst_buffer_map(buffer, &map, GST_MAP_READWRITE))
      return;
    auto *data = reinterpret_cast<gint16 *>(map.data);
    // Ramp both channels together after WebRTC sees the full microphone
    for (int i = 0; i < 480; ++i) {
      gain += std::clamp(target - gain, -1.f / 48, 1.f / 96);
      for (int c = 0; c < channels; ++c, ++data)
        *data = gint16(*data * gain);
    }
    gst_buffer_unmap(buffer, &map);
  }

  void record(GstBuffer *buffer) {
    Stereo block{};
    if (!GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_GAP)) {
      float mixed[960];
      if (gst_buffer_extract(buffer, 0, mixed, sizeof mixed) != sizeof mixed)
        return;
      for (size_t i = 0; i < block.size(); ++i)
        block[i] = gint16(std::clamp(mixed[i] * 32768.f, -32768.f, 32767.f));
    }
    QMutexLocker guard(&lock);
    samples[written % history] = block;
    render[written % history] = signature(block.data(), 2, speakerMean);
    lastWrite = g_get_monotonic_time();
    ++written;
  }

  GstPadProbeReturn reference(GstPadProbeInfo *info) {
    target = 1;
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
      mic.fill(0);
      micMean = 0;
      gain = 1;
      candidate = -1;
    }
    const auto key = signature(block.data(), channels, micMean);
    std::copy(mic.begin() + bins, mic.end(), mic.begin());
    std::copy(key.begin(), key.end(), mic.end() - bins);
    const auto expected = cursor - delay;
    const auto before = delay;
    bool live;
    {
      QMutexLocker guard(&lock);
      live = written && g_get_monotonic_time() - lastWrite < maxBacklog * 10000;
      if (!live) {
        delay = 0;
        candidate = -1;
        cursor = -1;
        mic.fill(0);
      }
      // Only a sustained backlog indicates lost capture frames
      const auto backlog = written - 1 - cursor;
      late = backlog > 4 ? late + 1 : 0;
      if (cursor < 0 || backlog > maxBacklog || late == maxBacklog) {
        cursor = written - 1;
        late = 0;
      }
      if (cursor >= written) {
        // A late render callback must not repeat an older reference frame
        if (delay > 0)
          --delay;
        cursor = written - 1;
      }
      if (live) {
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
    if (live)
      match();
    if (trace) {
      if (blocks % 100 == 99 || before != delay || discont)
        g_print("AEC ref block=%u lag_ms=%d shift_ms=%d->%d skipped=%u "
                "repeated=%u missing=%u%s\n",
                blocks, candidate < 0 ? -1 : candidate * 10 / bins, before * 10,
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
