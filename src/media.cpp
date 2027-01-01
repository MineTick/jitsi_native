#ifdef JITSI_NATIVE_TCP_QUEUE
#include "media_socket.h"
#endif
#include "jitsi-native/src/audio.h"
#include "jitsi-native/src/echo.h"
#include "jitsi-native/src/media.cxx.h"
#include "jitsi-native/src/native.h"
#include <QHash>
#include <QImage>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QMutex>
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstring>
#include <deque>
#include <gst/app/gstappsink.h>
#include <gst/app/gstappsrc.h>
#include <gst/rtp/gstrtcpbuffer.h>
#include <gst/rtp/gstrtpbuffer.h>
#include <gst/video/video.h>
#include <gst/webrtc/webrtc.h>
#include <initializer_list>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

// The still must survive a peer replacement without retaining capture buffers
struct ScreenShare {
  mutable QMutex lock;
  bool paused = false;
  std::weak_ptr<GstSample> last;
  std::shared_ptr<GstSample> still;
  GstClockTime repeated = GST_CLOCK_TIME_NONE;

  bool repeatDue(GstClockTime pts) const {
    return !GST_CLOCK_TIME_IS_VALID(repeated) || pts < repeated ||
           pts - repeated >= GST_SECOND;
  }
};

std::shared_ptr<ScreenShare> new_screen_share() {
  return std::make_shared<ScreenShare>();
}

bool screen_paused(const ScreenShare &share) {
  QMutexLocker lock(&share.lock);
  return share.paused;
}

void pause_screen(const std::shared_ptr<ScreenShare> &share, bool paused) {
  QMutexLocker lock(&share->lock);
  if (share->paused == paused)
    return;
  share->paused = paused;
  share->repeated = GST_CLOCK_TIME_NONE;
  share->still.reset();
  const auto last = share->last.lock();
  share->last.reset();
  if (paused && last) {
    g_autoptr(GstBuffer) copy =
        gst_buffer_copy_deep(gst_sample_get_buffer(last.get()));
    if (copy) {
      GST_BUFFER_FLAG_UNSET(copy, GST_BUFFER_FLAG_DISCONT);
      share->still.reset(gst_sample_new(copy, gst_sample_get_caps(last.get()),
                                        nullptr, nullptr),
                         gst_sample_unref);
    }
  }
}

namespace {
QMutex framesLock;
QHash<quint32, QImage> frames;
QHash<quint32, std::shared_ptr<GstSample>> previews;
using EventsPtr = std::shared_ptr<rust::Box<Events>>;
struct Mix {
  struct Input {
    GstElement *source;
    GstPad *gain;
  };
  QMutex lock;
  QHash<guint, double> levels;
  QHash<guint, Input> inputs;
  GstElement *output = nullptr;
  std::shared_ptr<Echo> echo;

  void prepare(EventsPtr events, bool test);
  GstElement *attach(guint ssrc);
};

struct Context {
  EventsPtr events;
  guint id;
  GstElement *source = nullptr;
  guint ssrc = 0;
  QMutex *playbackLock = nullptr;
  guint64 energy = 0;
  gsize count = 0;
  GstClockTime captureStart = GST_CLOCK_TIME_NONE;
  GstClockTime callStart = GST_CLOCK_TIME_NONE;
  GstClockTime keepUntil = 0;
  std::atomic_bool micFailed{false};
  ~Context() { gst_clear_object(&source); }
  void send(const char *kind, const char *value = "") {
    (*events)->notify(kind, id, value);
  }

  void meter(GstBuffer *buffer) {
    if (GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_GAP))
      return;
    GstMapInfo map;
    if (!gst_buffer_map(buffer, &map, GST_MAP_READ))
      return;
    for (gsize i = 0; i + 1 < map.size; i += 2) {
      const auto s = static_cast<gint16>(GST_READ_UINT16_LE(map.data + i));
      energy += s * s;
    }
    count += map.size / 2;
    gst_buffer_unmap(buffer, &map);
    if (count < (id == 4 || stereo ? 5760u : 2880u))
      return;
    const double power = double(energy) / count;
    count = energy = 0;
    if (power < 230 * 230)
      return;
    const double db = 10 * std::log10(power / (32768.0 * 32768.0));
    const int level = std::clamp(int((db + 43) * 3), 1, 100);
    (*events)->notify("voice", ssrc, std::to_string(level));
  }
  bool stereo = false;
  bool lossless = false;
  std::shared_ptr<ScreenShare> screen = nullptr;
  Echo *echo = nullptr;
};

void connect(GstElement *element, const char *signal, GCallback callback,
             Context *ctx) {
  g_signal_connect_data(
      element, signal, callback, ctx,
      [](gpointer data, GClosure *) { delete static_cast<Context *>(data); },
      GConnectFlags(0));
}

GstBusSyncReply bus(GstBus *, GstMessage *message, gpointer data) {
  auto *ctx = static_cast<Context *>(data);
  // An unplug can post both ERROR and EOS for the same microphone.
  if (ctx->id == 0 &&
      (GST_MESSAGE_TYPE(message) == GST_MESSAGE_ERROR ||
       GST_MESSAGE_TYPE(message) == GST_MESSAGE_EOS) &&
      ctx->micFailed.exchange(true)) {
    gst_message_unref(message);
    return GST_BUS_DROP;
  }
  if (GST_MESSAGE_TYPE(message) == GST_MESSAGE_ERROR) {
    GError *error = nullptr;
    gst_message_parse_error(message, &error, nullptr);
    ctx->send(ctx->id == 3 ? "error" : "device", error->message);
    g_error_free(error);
  } else if (GST_MESSAGE_TYPE(message) == GST_MESSAGE_EOS) {
    if (ctx->id < 3)
      ctx->send("device", "Источник захвата отключён");
    else if (ctx->id == 4)
      ctx->send("device", "Устройство вывода отключено");
  } else if (GST_MESSAGE_TYPE(message) == GST_MESSAGE_LATENCY) {
    if (ctx->id == 3)
      ctx->send("latency");
  }
  gst_message_unref(message);
  return GST_BUS_DROP;
}

void watch(GstElement *pipeline, EventsPtr events, guint id) {
  if (id == 0 || id == 4)
    watch_audio(pipeline);
  auto *b = gst_element_get_bus(pipeline);
  gst_bus_set_sync_handler(b, bus, new Context{events, id}, [](gpointer data) {
    delete static_cast<Context *>(data);
  });
  gst_object_unref(b);
}

QImage receivedFrame(GstSample *sample) {
  GstVideoInfo info;
  if (!gst_video_info_from_caps(&info, gst_sample_get_caps(sample)) ||
      GST_VIDEO_INFO_FORMAT(&info) != GST_VIDEO_FORMAT_BGRx)
    return {};
  auto frame = std::make_unique<GstVideoFrame>();
  auto *buffer = gst_sample_get_buffer(sample);
  if (!gst_video_frame_map(frame.get(), &info, buffer, GST_MAP_READ))
    return {};
  // Keep the read-only mapping until Qt releases its last copy of the image
  auto release = [](void *data) {
    auto *frame = static_cast<GstVideoFrame *>(data);
    gst_video_frame_unmap(frame);
    delete frame;
  };
  const auto stride = frame->info.stride[0];
  const auto size = gst_buffer_get_size(buffer);
  QImage image;
  if (stride >= info.width * 4 && frame->info.offset[0] <= size &&
      gsize(stride) * info.height <= size - frame->info.offset[0])
    image =
        QImage(static_cast<const uchar *>(frame->data[0]), info.width,
               info.height, stride, QImage::Format_RGB32, release, frame.get());
  if (image.isNull())
    gst_video_frame_unmap(frame.get());
  else
    frame.release();
  return image;
}

bool sameScreen(GstSample *a, GstSample *b) {
  auto *caps = gst_sample_get_caps(a);
  GstVideoInfo info;
  if (!gst_video_info_from_caps(&info, caps) ||
      GST_VIDEO_INFO_FORMAT(&info) != GST_VIDEO_FORMAT_I420)
    return false;
  GstVideoFrame first{}, second{};
  if (!gst_video_frame_map(&first, &info, gst_sample_get_buffer(a),
                           GST_MAP_READ))
    return false;
  bool equal = gst_video_frame_map(&second, &info, gst_sample_get_buffer(b),
                                   GST_MAP_READ);
  if (equal) {
    for (int c = 0; c < 3 && equal; ++c) {
      auto *left = GST_VIDEO_FRAME_COMP_DATA(&first, c);
      auto *right = GST_VIDEO_FRAME_COMP_DATA(&second, c);
      for (int y = 0; y < GST_VIDEO_INFO_COMP_HEIGHT(&info, c) && equal; ++y)
        equal =
            !std::memcmp(left + y * GST_VIDEO_FRAME_COMP_STRIDE(&first, c),
                         right + y * GST_VIDEO_FRAME_COMP_STRIDE(&second, c),
                         GST_VIDEO_INFO_COMP_WIDTH(&info, c));
    }
    gst_video_frame_unmap(&second);
  }
  gst_video_frame_unmap(&first);
  return equal;
}

bool skipScreenRepeat(GstSample *sample, GstSample *previous,
                      GstClockTime &keepUntil, bool lossless) {
  auto *buffer = gst_sample_get_buffer(sample);
  const auto pts = GST_BUFFER_PTS(buffer);
  const auto last = previous ? GST_BUFFER_PTS(gst_sample_get_buffer(previous))
                             : GST_CLOCK_TIME_NONE;
  // Leave the encoder time to refine text after motion or a format change
  if (!GST_CLOCK_TIME_IS_VALID(last) || !GST_CLOCK_TIME_IS_VALID(pts) ||
      GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_DISCONT) || pts < last ||
      (!lossless &&
       (pts - last < 80 * GST_MSECOND || pts - last >= GST_SECOND / 2)) ||
      !gst_caps_is_equal(gst_sample_get_caps(sample),
                         gst_sample_get_caps(previous))) {
    keepUntil = pts + 2 * GST_SECOND;
    return false;
  }
  // Lossless frames need no refinement or extra temporal-layer copy
  if (lossless)
    return pts >= keepUntil && pts - last < GST_SECOND &&
           sameScreen(sample, previous);
  // A small change may land on the disposable VP8 layer
  constexpr auto repeat = GST_SECOND / 5;
  if (!sameScreen(sample, previous))
    keepUntil = std::max(keepUntil, pts + repeat);
  return pts >= keepUntil && pts - last < repeat;
}

std::shared_ptr<GstSample> screenFrame(ScreenShare &share, GstSample *sample,
                                       bool refresh, GstClockTime &keepUntil,
                                       bool lossless) {
  QMutexLocker lock(&share.lock);
  if (share.paused) {
    // Even a keyframe request must use frozen pixels and caps
    const auto pts = GST_BUFFER_PTS(gst_sample_get_buffer(sample));
    if (!refresh && !share.repeatDue(pts))
      return {};
    share.repeated = pts;
    return share.still;
  }
  const auto previous = share.last.lock();
  if (skipScreenRepeat(sample, refresh ? nullptr : previous.get(), keepUntil,
                       lossless))
    return {};
  std::shared_ptr<GstSample> next(gst_sample_ref(sample), gst_sample_unref);
  share.last = next;
  return next;
}

GstFlowReturn sample(GstAppSink *sink, Context *ctx) {
  g_autoptr(GstSample) sample = gst_app_sink_pull_sample(sink);
  if (!sample)
    return GST_FLOW_EOS;
  auto *buffer = gst_sample_get_buffer(sample);
  static const bool trace = g_getenv("JITSI_NATIVE_VIDEO") != nullptr;
  if (trace && (!ctx->source || ctx->id == 4))
    g_printerr("video: %s\n", ctx->source ? "audio decoded PCM" : "decoded");
  if (ctx->source) {
    std::shared_ptr<GstSample> screen;
    if (ctx->id == 2) {
      const bool refresh =
          g_object_steal_data(G_OBJECT(ctx->source), "screen-refresh");
      screen = screenFrame(*ctx->screen, sample, refresh, ctx->keepUntil,
                           ctx->lossless);
      if (!screen)
        return GST_FLOW_OK;
    }
    auto *copy =
        gst_buffer_copy(screen ? gst_sample_get_buffer(screen.get()) : buffer);
    if (ctx->echo)
      ctx->echo->suppress(copy);
    if (ctx->id == 4) {
      // The sound card consumes PCM continuously, independent of RTP offsets
      GST_BUFFER_OFFSET(copy) = GST_BUFFER_OFFSET_END(copy) =
          GST_BUFFER_OFFSET_NONE;
      GST_BUFFER_FLAG_UNSET(copy, GST_BUFFER_FLAG_DISCONT);
    }
    GstClockTime pts = GST_CLOCK_TIME_NONE;
    if ((ctx->id == 0 || ctx->id == 2) && GST_BUFFER_PTS_IS_VALID(buffer)) {
      // Map capture time to the call clock without adding callback jitter
      const auto capture = GST_BUFFER_PTS(buffer);
      if (!GST_CLOCK_TIME_IS_VALID(ctx->callStart) ||
          capture < ctx->captureStart ||
          GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_DISCONT)) {
        ctx->captureStart = capture;
        ctx->callStart = gst_element_get_current_running_time(ctx->source);
      }
      if (GST_CLOCK_TIME_IS_VALID(ctx->callStart))
        pts = ctx->callStart + (capture - ctx->captureStart);
    }
    GST_BUFFER_PTS(copy) = GST_BUFFER_DTS(copy) = pts;
    // Queue a format change in order with the first frame at the new size
    if (ctx->id == 2) {
      g_autoptr(GstCaps) caps =
          gst_caps_copy(gst_sample_get_caps(screen.get()));
      int n, d;
      if (!gst_structure_get_fraction(gst_caps_get_structure(caps, 0),
                                      "framerate", &n, &d) ||
          !n || n > 30LL * d)
        gst_caps_set_simple(caps, "framerate", GST_TYPE_FRACTION, 30, 1,
                            nullptr);
      gst_app_src_set_caps(GST_APP_SRC(ctx->source), caps);
    }
    if (ctx->id == 0)
      ctx->meter(copy);
    {
      // The first buffer after an output restart needs the new base time
      QMutexLocker lock(ctx->playbackLock);
      gst_app_src_push_buffer(GST_APP_SRC(ctx->source), copy);
    }
    if (ctx->id == 1 || ctx->id == 2) {
      // Share the encoder's I420 buffer until a visible preview needs RGB
      {
        QMutexLocker lock(&framesLock);
        if (screen)
          previews[ctx->ssrc] = std::move(screen);
        else
          previews[ctx->ssrc].reset(gst_sample_ref(sample), gst_sample_unref);
      }
      (*ctx->events)->notify("frame", ctx->ssrc, "");
    }
    if (ctx->id == 4 && ctx->ssrc)
      ctx->meter(buffer);
  } else if (auto image = receivedFrame(sample); !image.isNull()) {
    {
      QMutexLocker lock(&framesLock);
      frames[ctx->id] = std::move(image);
    }
    ctx->send("frame");
  }
  return GST_FLOW_OK;
}

void samples(GstElement *bin, const char *name, Context *ctx) {
  auto *sink = gst_bin_get_by_name(GST_BIN(bin), name);
  connect(sink, "new-sample", G_CALLBACK(sample), ctx);
  gst_object_unref(sink);
}

GstElement *parse(const std::string &pipeline, bool bin, bool ghost = true) {
  GError *error = nullptr;
  auto *element =
      bin ? gst_parse_bin_from_description(pipeline.c_str(), ghost, &error)
          : gst_parse_launch(pipeline.c_str(), &error);
  if (error || !element) {
    std::string message = error ? error->message : "GStreamer pipeline";
    g_clear_error(&error);
    gst_clear_object(&element);
    throw std::runtime_error(message);
  }
  return element;
}

const std::string opus = "rtpopusdepay name=depay ! opusdec plc=true "
                         "use-inband-fec=true tolerance=10000000 ! "
                         "audioconvert ! ";
const std::string testSink = "audio/x-raw,format=S16LE ! appsink name=tone "
                             "sync=false async=false emit-signals=true";
const std::string pcm =
    "audio/x-raw,format=S16LE,channels=2,rate=48000,layout=interleaved";
const std::string playbackSink =
    pcm + " ! appsink name=speaker sync=false async=false emit-signals=true";

void filterOpusGaps(GstElement *branch) {
  g_autoptr(GstElement) depay = gst_bin_get_by_name(GST_BIN(branch), "depay");
  g_autoptr(GstPad) pad = gst_element_get_static_pad(depay, "src");
  gst_pad_add_probe(
      pad, GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM,
      [](GstPad *pad, GstPadProbeInfo *info, gpointer) {
        auto *event = GST_PAD_PROBE_INFO_EVENT(info);
        if (GST_EVENT_TYPE(event) == GST_EVENT_GAP) {
          GstClockTime duration;
          gst_event_parse_gap(event, nullptr, &duration);
          // With FEC, opusdec can retry sub-frame gaps instead of decoding
          if (duration < 2500 * GST_USECOND) {
            GST_INFO_OBJECT(pad, "Ignoring sub-frame Opus gap");
            return GST_PAD_PROBE_DROP;
          }
          // A long outage can enqueue stale concealment before fresh speech
          if (GST_CLOCK_TIME_IS_VALID(duration) && duration > 120 * GST_MSECOND)
            return GST_PAD_PROBE_DROP;
        }
        return GST_PAD_PROBE_OK;
      },
      nullptr, nullptr);
}

void Mix::prepare(EventsPtr events, bool test) {
  if (output)
    return;
  output = parse(
      "audiomixer name=mixer force-live=true start-time-selection=first "
      "ignore-inactive-pads=true latency=80000000 "
      "output-buffer-duration=10000000 "
      "alignment-threshold=80000000 ! "
      "audio/x-raw,format=F32LE,channels=2,rate=48000,layout=interleaved ! "
      "audioconvert dithering=none ! audioresample quality=10 ! " +
          std::string(test ? "audio/x-raw,format=F32LE ! fakesink name=monitor "
                             "sync=true signal-handoffs=true"
                           : audioSink),
      false);
  // The mixer keeps running when the microphone filter is replaced.
  g_autoptr(GstElement) mixer = gst_bin_get_by_name(GST_BIN(output), "mixer");
  g_autoptr(GstPad) pad = gst_element_get_static_pad(mixer, "src");
  gst_pad_add_probe(
      pad, GST_PAD_PROBE_TYPE_BUFFER,
      [](GstPad *, GstPadProbeInfo *info, gpointer data) {
        if (auto echo = std::atomic_load(&static_cast<Mix *>(data)->echo))
          echo->record(GST_PAD_PROBE_INFO_BUFFER(info));
        return GST_PAD_PROBE_OK;
      },
      this, nullptr);
  watch(output, events, 4);
}

GstElement *Mix::attach(guint ssrc) {
  if (ssrc && inputs.contains(ssrc))
    return inputs.value(ssrc).source;
  // Bound queued speech by PCM size (320 ms at 48 kHz, stereo S16), since
  // buffers in a late burst share arrival times. This is not a prefill.
  auto *src =
      parse("appsrc is-live=true do-timestamp=true format=time caps=\"" + pcm +
                "\" max-bytes=61440 leaky-type=downstream",
            false);
  g_autoptr(GstElement) mixer = gst_bin_get_by_name(GST_BIN(output), "mixer");
  if (!gst_bin_add(GST_BIN(output), src)) {
    gst_object_unref(src);
    throw std::runtime_error("Не удалось добавить звук участника");
  }
  g_autoptr(GstPad) pad = gst_element_get_static_pad(src, "src");
  g_autoptr(GstPad) gain = gst_element_request_pad_simple(mixer, "sink_%u");
  if (!gain || gst_pad_link(pad, gain) != GST_PAD_LINK_OK ||
      !gst_element_sync_state_with_parent(src)) {
    if (gain)
      gst_element_release_request_pad(mixer, gain);
    gst_element_set_state(src, GST_STATE_NULL);
    gst_bin_remove(GST_BIN(output), src);
    throw std::runtime_error("Не удалось подключить звук участника");
  }
  g_object_set(gain, "volume", levels.value(ssrc, 1.0), nullptr);
  inputs.insert(ssrc, {src, gain});
  return src;
}

void playback(GstElement *branch, EventsPtr events, guint ssrc, Mix &mix,
              bool test = false) {
  QMutexLocker guard(&mix.lock);
  mix.prepare(events, test);
  auto *src = mix.attach(ssrc);
  auto *output = mix.output;
  if (test) {
    // Hold decoded speech, then deliver the queued frames in a burst
    g_autoptr(GstElement) speaker =
        gst_bin_get_by_name(GST_BIN(branch), "speaker");
    g_autoptr(GstPad) decoded = gst_element_get_static_pad(speaker, "sink");
    gst_pad_add_probe(
        decoded, GST_PAD_PROBE_TYPE_BUFFER,
        [](GstPad *, GstPadProbeInfo *, gpointer data) {
          auto *ctx = static_cast<Context *>(data);
          if (++ctx->count == 12)
            g_usleep(220000);
          if (ctx->count < 40)
            return GST_PAD_PROBE_OK;
          if (g_object_class_find_property(G_OBJECT_GET_CLASS(ctx->source),
                                           "dropped")) {
            guint64 dropped = 0;
            g_object_get(ctx->source, "dropped", &dropped, nullptr);
            if (dropped)
              ctx->send("device", "decoded speech dropped after a burst");
          }
          return GST_PAD_PROBE_REMOVE;
        },
        new Context{events, 4, GST_ELEMENT(gst_object_ref(src))},
        [](gpointer data) { delete static_cast<Context *>(data); });
    g_autoptr(GstElement) sink =
        gst_bin_get_by_name(GST_BIN(output), "monitor");
    auto notify = [](GstElement *, GstBuffer *buf, GstPad *pad, Context *ctx) {
      if (!GST_BUFFER_PTS_IS_VALID(buf))
        ctx->send("device", "missing playback timestamp");
      if (GST_BUFFER_FLAG_IS_SET(buf, GST_BUFFER_FLAG_GAP))
        return;
      if (ctx->count++ == 0) {
        g_autoptr(GstCaps) caps = gst_pad_get_current_caps(pad);
        g_autoptr(GstCaps) expected = gst_caps_from_string(
            "audio/x-raw,format=F32LE,channels=2,rate=48000");
        if (!gst_caps_is_subset(caps, expected))
          ctx->send("device", "expected float stereo at 48 kHz on playback");
      }
      GstMapInfo map;
      if (gst_buffer_map(buf, &map, GST_MAP_READ)) {
        float peak = 0;
        for (gsize i = 0; i + 3 < map.size; i += 4)
          peak = std::max(peak, std::abs(GST_READ_FLOAT_LE(map.data + i)));
        if (peak > 1000.0f / 32768)
          (*ctx->events)->notify("played", qRound(peak * 32768), "");
        gst_buffer_unmap(buf, &map);
      }
    };
    connect(sink, "handoff", G_CALLBACK(+notify), new Context{events, 4});
  }
  samples(branch, "speaker",
          new Context{events, 4, GST_ELEMENT(gst_object_ref(src)), ssrc,
                      &mix.lock});
  gst_element_set_state(output, GST_STATE_PLAYING);
}

void listenForTone(GstElement *bin, EventsPtr events) {
  auto listen = [](GstAppSink *sink, Context *ctx) {
    g_autoptr(GstSample) block = gst_app_sink_pull_sample(sink);
    if (!block)
      return GST_FLOW_EOS;
    auto *buffer = gst_sample_get_buffer(block);
    GstMapInfo map;
    if (gst_buffer_map(buffer, &map, GST_MAP_READ)) {
      int peak = 0;
      for (gsize i = 0; i + 1 < map.size; i += 2) {
        auto value = static_cast<gint16>(GST_READ_UINT16_LE(map.data + i));
        peak = std::max(peak, std::abs(value));
      }
      (*ctx->events)
          ->notify("tone", peak, std::to_string(GST_BUFFER_PTS(buffer)));
      gst_buffer_unmap(buffer, &map);
    }
    return GST_FLOW_OK;
  };
  g_autoptr(GstElement) sink = gst_bin_get_by_name(GST_BIN(bin), "tone");
  connect(sink, "new-sample", G_CALLBACK(+listen), new Context{events, 0});
}

const std::string picture =
    " ! videoconvert n-threads=2 ! "
    "video/x-raw,format=BGRx ! appsink name=picture max-buffers=1 "
    "drop=true sync=false async=false emit-signals=true";
const std::string vp8 =
    "rtpvp8depay request-keyframe=true wait-for-keyframe=true ! "
    "vp8dec threads=3 discard-corrupted-frames=true" +
    picture;
const std::string avcPay =
    " ! rtph264pay config-interval=-1 aggregate-mode=zero-latency";
const std::string &avcDecoder() {
  static const auto decoder = [] {
    const std::string depay =
        "rtph264depay request-keyframe=true wait-for-keyframe=true ! "
        "video/x-h264,alignment=au ! h264parse ! ";
    for (auto *name : {"avdec_h264 max-threads=3 output-corrupt=false "
                       "discard-corrupted-frames=true",
                       "openh264dec"}) {
      try {
        auto pipeline = depay + name + picture;
        g_autoptr(GstElement) test = parse(pipeline, true);
        if (g_getenv("JITSI_NATIVE_VIDEO"))
          g_printerr("video: h264 decoder %s\n",
                     g_str_has_prefix(name, "avdec_") ? "avdec_h264"
                                                      : "openh264dec");
        return pipeline;
      } catch (const std::runtime_error &) {
        continue;
      }
    }
    if (g_getenv("JITSI_NATIVE_VIDEO"))
      g_printerr("video: h264 decoder unavailable\n");
    return std::string{};
  }();
  return decoder;
}
const std::string vp9Depay =
    "rtpvp9depay request-keyframe=true wait-for-keyframe=true ! ";
const std::string vp9Software =
    "vp9dec threads=3 discard-corrupted-frames=true";
const std::string vp9 = vp9Depay + vp9Software;
const std::string hevc =
    "rtph265depay request-keyframe=true wait-for-keyframe=true ! "
    "video/x-h265,alignment=au ! h265parse ! "
    "avdec_h265 max-threads=3 output-corrupt=false "
    "discard-corrupted-frames=true";
const std::string vp9Screen =
    "vp9enc name=screenencoder deadline=1 cpu-used=5 threads=3 row-mt=true "
    "tile-columns=1 lag-in-frames=0 keyframe-max-dist=120 min-quantizer=0 "
    "max-quantizer=0 ! rtpvp9pay picture-id-mode=15-bit";
const std::string hevcScreen =
    "videoconvert ! video/x-raw,format=NV12 ! nvh265enc name=screenencoder "
    "preset=p4 tune=lossless rc-mode=constqp qp-const-i=0 qp-const-p=0 "
    "zerolatency=true gop-size=120 ! video/x-h265,profile=main,"
    "stream-format=byte-stream,alignment=au ! rtph265pay config-interval=-1 "
    "aggregate-mode=zero-latency";

bool checkDesktop(const std::string &encoder, const std::string &decoder,
                  const std::string &caps) try {
  // QP zero alone does not guarantee a lossless hardware configuration
  const auto test = std::string("videotestsrc num-buffers=2 pattern=smpte ! ") +
                    caps +
                    ",framerate=30/1 ! tee name=t t. ! queue ! "
                    "appsink name=before sync=false t. ! queue ! " +
                    encoder + " mtu=1200 ! " + decoder +
                    " ! videoconvert ! video/x-raw,format=I420 ! "
                    "appsink name=after sync=false";
  g_autoptr(GstElement) pipe = parse(test, false);
  g_autoptr(GstElement) before = gst_bin_get_by_name(GST_BIN(pipe), "before");
  g_autoptr(GstElement) after = gst_bin_get_by_name(GST_BIN(pipe), "after");
  bool ok = gst_element_set_state(pipe, GST_STATE_PLAYING) !=
            GST_STATE_CHANGE_FAILURE;
  for (int i = 0; i < 2 && ok; ++i) {
    g_autoptr(GstSample) a =
        gst_app_sink_try_pull_sample(GST_APP_SINK(before), GST_SECOND);
    g_autoptr(GstSample) b =
        gst_app_sink_try_pull_sample(GST_APP_SINK(after), GST_SECOND);
    ok = a && b && sameScreen(a, b);
  }
  gst_element_set_state(pipe, GST_STATE_NULL);
  return ok;
} catch (const std::runtime_error &) {
  return false;
}

bool hasElements(std::initializer_list<const char *> names) {
  // The registry can outlive a driver or plugin update
  for (auto *name : names) {
    g_autoptr(GstElement) element = gst_element_factory_make(name, nullptr);
    if (!element)
      return false;
  }
  return true;
}

#ifndef Q_OS_MACOS
// niri can offer only DMA-BUF. Let EGL import the advertised modifier
// before the CPU motion detector and scaler access the pixels.
const std::string dmaImport =
    " ! capsfilter caps=\"video/x-raw(memory:DMABuf),format=DMA_DRM,"
    "pixel-aspect-ratio=1/1;video/x-raw,pixel-aspect-ratio=1/1\" ! "
    "glupload ! glcolorconvert ! video/x-raw(memory:GLMemory),format=RGBA,"
    "texture-target=2D ! gldownload";

bool canImportDmaBuf() {
  return hasElements({"glupload", "glcolorconvert", "gldownload"});
}
#endif

const std::string &vp9Decoder() {
  // Odd dimensions yielded different pixels with NVDEC
  static const auto accelerated =
      vp9Depay +
      "vp9parse ! video/x-vp9,alignment=frame ! switchbin name=decoder "
      "num-paths=2 path0::caps=\"video/x-vp9,profile=(string)0,"
      "width=(int)[128,8192,2],height=(int)[128,8192,2]\" "
      "path0::element=\"nvvp9dec max-display-delay=0 "
      "discard-corrupted-frames=true\" path1::caps=\"video/x-vp9\" "
      "path1::element=\"" +
      vp9Software +
      "\" ! videoconvert n-threads=2 ! capsfilter caps=video/x-raw,format=I420";
  static const bool available =
      hasElements({"nvvp9dec", "vp9dec", "vp9parse", "switchbin"}) &&
      checkDesktop(vp9Screen, accelerated,
                   "video/x-raw,format=I420,width=320,height=180");
  return available ? accelerated : vp9;
}

struct VideoRecovery {
  static constexpr int maxRequests = 3;
  static constexpr unsigned vpxRecoverySeconds = 10;
  static constexpr guint maxRepairMs = 1500;
  bool vpx = false;
  guint ssrc = 0;
  bool nack = true;
  guint payload = 0;
  bool canRefresh = false;
  guint64 pushed = 0;
  qint64 frame = 0;
  unsigned stalled = 0;
  guint64 reportedLost = 0, reportedPushed = 0;
  unsigned ticks = 0;
  guint64 lost = 0, late = 0, requests = 0;
  unsigned misses = 0, extended = 0;

  bool needsKeyframe(guint64 totalPushed, qint64 currentFrame) {
    const auto previous = std::exchange(pushed, totalPushed);
    const auto decoded = std::exchange(frame, currentFrame);
    // Silence on a static screen is normal, packets without pictures are not
    if (totalPushed <= previous || currentFrame != decoded) {
      stalled = 0;
      return false;
    }
    return ++stalled % 4 == 2;
  }

  int downloadLoss(guint64 totalLost, guint64 totalPushed) {
    int loss = -1;
    if (totalLost >= reportedLost && totalPushed >= reportedPushed) {
      if (++ticks % 2)
        return -1;
      const auto missing = totalLost - reportedLost;
      const auto packets = totalPushed - reportedPushed + missing;
      // Combine sparse intervals without carrying old loss across long pauses
      if (packets && packets < 20 && ticks < 6)
        return -1;
      if (packets >= 20)
        loss = int(missing * 100 / packets);
    }
    reportedLost = totalLost;
    reportedPushed = totalPushed;
    ticks = 0;
    return loss;
  }

  guint window(guint64 totalLost, guint64 totalLate, guint64 totalRequests) {
    const auto previous = extended;
    if (extended)
      --extended;
    if (totalLate > late) {
      const bool burst = totalLate - late >= 2;
      if (vpx) {
        const bool repeat = frame && previous && burst && totalLost > lost;
        extended = repeat ? 2 * vpxRecoverySeconds
                          : std::max(extended, vpxRecoverySeconds);
      } else if (misses < 2 && burst) {
        extended = 5;
      }
      misses = 0;
    } else if (totalLost > lost && misses < 2) {
      // Keep waiting if most requested packets still make it in time
      const auto missing = totalLost - lost;
      misses = totalRequests - requests <= 2 * maxRequests * missing
                   ? misses + 1
                   : 0;
    }
    lost = totalLost;
    late = totalLate;
    requests = totalRequests;
    // A single late fragment can invalidate the entire recovery keyframe
    if (vpx && (!frame || (stalled >= 2 && extended))) {
      misses = 0;
      return maxRepairMs;
    }
    if (misses == 2) {
      extended = 0;
      return 320u;
    }
    if (extended > vpxRecoverySeconds)
      return maxRepairMs;
    return extended ? 900u : 600u;
  }
};

struct AudioRecovery {
  static constexpr guint normalMs = 120;
  guint64 late = 0;
  unsigned extended = 0;

  guint window(guint64 totalLate) {
    const auto previous = std::exchange(late, totalLate);
    // A longer deadline only helps packets that eventually arrive
    if (totalLate > previous && (extended || totalLate - previous >= 2))
      extended = 8;
    else if (totalLate < previous)
      extended = 0;
    else if (extended)
      --extended;
    return extended ? 200u : normalMs;
  }
};

// Keep per-packet debug formatting off the streaming threads
struct RtpTrace {
  std::atomic<guint> received{0}, stamps{0};
  GstClockTime pts = GST_CLOCK_TIME_NONE;
  guint64 pushed = 0, lost = 0, late = 0, requests = 0;
  guint window = 0;

  void report(bool video, guint latency, guint64 out, guint64 gaps,
              guint64 delayed, guint64 rtx) {
    auto log = [video](const char *name, guint64 count) {
      if (count)
        g_printerr("video: %sRTP %s %" G_GUINT64_FORMAT "\n",
                   video ? "" : "audio ", name, count);
    };
    auto delta = [](guint64 &last, guint64 total) {
      return total - std::min(total, std::exchange(last, total));
    };
    log("received", received.exchange(0));
    log("released", delta(pushed, out));
    log("lost", delta(lost, gaps));
    log(video ? "too late" : "late", delta(late, delayed));
    if (video) {
      log("frame timestamp", stamps.exchange(0));
      log("retransmission requested", delta(requests, rtx));
    }
    if (std::exchange(window, latency) != latency)
      g_printerr("video: %sRTP repair window %u ms\n", video ? "" : "audio ",
                 latency);
  }
};

void traceRtp(GstElement *jitter, GstPad *sink, bool video) {
  auto *trace = new RtpTrace;
  g_object_set_data_full(G_OBJECT(jitter), "rtp-trace", trace,
                         [](gpointer p) { delete static_cast<RtpTrace *>(p); });
  gst_pad_add_probe(
      sink,
      GstPadProbeType(GST_PAD_PROBE_TYPE_BUFFER |
                      GST_PAD_PROBE_TYPE_BUFFER_LIST),
      [](GstPad *, GstPadProbeInfo *info, gpointer p) {
        const auto count =
            GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_BUFFER
                ? 1u
                : gst_buffer_list_length(GST_PAD_PROBE_INFO_BUFFER_LIST(info));
        static_cast<RtpTrace *>(p)->received += count;
        return GST_PAD_PROBE_OK;
      },
      trace, nullptr);
  if (!video)
    return;
  g_printerr("video: RTP video caps\n");
  g_autoptr(GstPad) src = gst_element_get_static_pad(jitter, "src");
  gst_pad_add_probe(
      src, GST_PAD_PROBE_TYPE_BUFFER,
      [](GstPad *, GstPadProbeInfo *info, gpointer p) {
        auto *trace = static_cast<RtpTrace *>(p);
        const auto pts = GST_BUFFER_PTS(GST_PAD_PROBE_INFO_BUFFER(info));
        if (GST_CLOCK_TIME_IS_VALID(pts) &&
            std::exchange(trace->pts, pts) != pts)
          ++trace->stamps;
        return GST_PAD_PROBE_OK;
      },
      trace, nullptr);
}

void adaptJitter(GstBin *bin, Events &events) {
  g_autoptr(GstIterator) it =
      gst_bin_iterate_all_by_element_factory_name(bin, "rtpjitterbuffer");
  auto adjust = [](const GValue *value, gpointer data) {
    auto *jitter = G_OBJECT(g_value_get_object(value));
    auto *recovery = static_cast<VideoRecovery *>(
        g_object_get_data(jitter, "video-recovery"));
    auto *audio = static_cast<AudioRecovery *>(
        g_object_get_data(jitter, "audio-recovery"));
    if (!recovery && !audio)
      return;
    g_autoptr(GstStructure) stats = nullptr;
    guint current;
    g_object_get(jitter, "stats", &stats, "latency", &current, nullptr);
    guint64 lost, late, requests;
    if (!stats || !gst_structure_get_uint64(stats, "num-lost", &lost) ||
        !gst_structure_get_uint64(stats, "num-late", &late) ||
        !gst_structure_get_uint64(stats, "rtx-count", &requests))
      return;
    guint64 pushed;
    const bool counted = gst_structure_get_uint64(stats, "num-pushed", &pushed);
    auto *trace =
        static_cast<RtpTrace *>(g_object_get_data(jitter, "rtp-trace"));
    if (trace && counted)
      trace->report(recovery != nullptr, current, pushed, lost, late, requests);
    if (audio) {
      const auto next = audio->window(late);
      if (current != next)
        g_object_set(jitter, "latency", next, nullptr);
      return;
    }
    if (counted) {
      if (recovery->canRefresh || recovery->vpx) {
        QMutexLocker lock(&framesLock);
        const auto key = frames.value(recovery->ssrc).cacheKey();
        lock.unlock();
        if (recovery->needsKeyframe(pushed, key) && recovery->canRefresh) {
          g_autoptr(GstPad) sink =
              gst_element_get_static_pad(GST_ELEMENT(jitter), "sink");
          auto *event = gst_video_event_new_upstream_force_key_unit(
              GST_CLOCK_TIME_NONE, TRUE, 0);
          gst_structure_set(gst_event_writable_structure(event), "ssrc",
                            G_TYPE_UINT, recovery->ssrc, "payload", G_TYPE_UINT,
                            recovery->payload, nullptr);
          const bool sent = gst_pad_push_event(sink, event);
          if (g_getenv("JITSI_NATIVE_VIDEO"))
            g_printerr("video: stalled keyframe request %d\n", int(sent));
        }
      }
      const auto loss = recovery->downloadLoss(lost, pushed);
      if (loss >= 0)
        static_cast<Events *>(data)->notify("video-loss", recovery->ssrc,
                                            std::to_string(loss));
    }
    if (!recovery->nack)
      return;
    const guint next = recovery->window(lost, late, requests);
    if (current != next)
      g_object_set(jitter, "latency", next, "rtx-min-retry-timeout",
                   next == 320 ? 90 : 180, nullptr);
  };
  while (gst_iterator_foreach(it, adjust, &events) == GST_ITERATOR_RESYNC)
    gst_iterator_resync(it);
}

void configureJitter(GstElement *, GstElement *jitter, guint session, guint,
                     gpointer) {
  // A screen added after negotiation has no SSRC in the bundled SDP
  g_autoptr(GstPad) sink = gst_element_get_static_pad(jitter, "sink");
  gst_pad_add_probe(
      sink, GST_PAD_PROBE_TYPE_BUFFER,
      [](GstPad *pad, GstPadProbeInfo *info, gpointer data) {
        g_autoptr(GstElement) jitter = gst_pad_get_parent_element(pad);
        if (!jitter)
          return GST_PAD_PROBE_REMOVE;
        // Keep the first playout deadline short, extend only later gap timers
        if (g_object_get_data(G_OBJECT(jitter), "video-recovery")) {
          g_object_set(jitter, "latency", VideoRecovery::maxRepairMs, nullptr);
          return GST_PAD_PROBE_REMOVE;
        }
        GstRTPBuffer packet = GST_RTP_BUFFER_INIT;
        if (!gst_rtp_buffer_map(GST_PAD_PROBE_INFO_BUFFER(info), GST_MAP_READ,
                                &packet))
          return GST_PAD_PROBE_OK;
        const guint pt = gst_rtp_buffer_get_payload_type(&packet);
        const guint ssrc = gst_rtp_buffer_get_ssrc(&packet);
        gst_rtp_buffer_unmap(&packet);
        g_autoptr(GstObject) rtp = gst_object_get_parent(GST_OBJECT(jitter));
        g_autoptr(GstCaps) caps = nullptr;
        if (rtp)
          g_signal_emit_by_name(rtp, "request-pt-map", GPOINTER_TO_UINT(data),
                                pt, &caps);
        // An unknown payload can precede the negotiated codec on the same SSRC
        if (!caps || !gst_caps_get_size(caps))
          return GST_PAD_PROBE_OK;
        auto *s = gst_caps_get_structure(caps, 0);
        const auto *media = gst_structure_get_string(s, "media");
        if (!media)
          return GST_PAD_PROBE_OK;
        gboolean nack = FALSE;
        gst_structure_get_boolean(s, "rtcp-fb-nack", &nack);
        g_object_set(jitter, "do-retransmission", nack, nullptr);
        if (g_getenv("JITSI_NATIVE_VIDEO"))
          traceRtp(jitter, pad, g_str_equal(media, "video"));
        if (g_str_equal(media, "video")) {
          const char *codec = gst_structure_get_string(s, "encoding-name");
          const bool vpx =
              g_strcmp0(codec, "VP8") == 0 || g_strcmp0(codec, "VP9") == 0;
          auto *recovery = new VideoRecovery{vpx, ssrc, bool(nack), pt};
          recovery->canRefresh =
              gst_structure_has_field(s, "rtcp-fb-nack-pli") ||
              gst_structure_has_field(s, "rtcp-fb-ccm-fir");
          if (nack && vpx && g_object_get_data(G_OBJECT(rtp), "relay-only"))
            recovery->extended = VideoRecovery::vpxRecoverySeconds;
          g_object_set_data_full(
              G_OBJECT(jitter), "video-recovery", recovery,
              [](gpointer data) { delete static_cast<VideoRecovery *>(data); });
          g_object_set(jitter, "faststart-min-packets", 2u, "rtx-next-seqnum",
                       FALSE, "rtx-delay", vpx ? 25 : 5, "rtx-delay-reorder", 0,
                       "rtx-min-retry-timeout", 180, "rtx-max-retries",
                       VideoRecovery::maxRequests, nullptr);
          if (nack && vpx)
            return GST_PAD_PROBE_OK;
          g_object_set(jitter, "latency", nack ? 600u : 320u, nullptr);
        } else if (g_str_equal(media, "audio")) {
          g_object_set_data_full(
              G_OBJECT(jitter), "audio-recovery", new AudioRecovery,
              [](gpointer data) { delete static_cast<AudioRecovery *>(data); });
        }
        return GST_PAD_PROBE_REMOVE;
      },
      GUINT_TO_POINTER(session), nullptr);
}

void watchJitter(GstElement *rtp, bool relay) {
  // Idle ULPFEC decoders hide Opus loss events on additional SSRCs
  auto added = [](GstBin *, GstElement *child, gpointer) {
    auto *factory = gst_element_get_factory(child);
    if (!factory || !g_str_equal(GST_OBJECT_NAME(factory), "rtpulpfecdec"))
      return;
    guint pt = 0;
    g_object_get(child, "pt", &pt, nullptr);
    if (!pt)
      g_object_set(child, "passthrough", TRUE, nullptr);
  };
  g_signal_connect(rtp, "element-added", G_CALLBACK(+added), nullptr);
  g_object_set_data(G_OBJECT(rtp), "relay-only", GINT_TO_POINTER(relay));
  g_signal_connect_after(rtp, "new-jitterbuffer", G_CALLBACK(configureJitter),
                         nullptr);
}

void received(GstElement *rtc, GstPad *pad, Context *ctx) {
  if (GST_PAD_DIRECTION(pad) != GST_PAD_SRC)
    return;
  g_autoptr(GstCaps) caps = gst_pad_get_current_caps(pad);
  if (!caps || gst_caps_is_empty(caps))
    return;
  auto *s = gst_caps_get_structure(caps, 0);
  guint id = 0;
  gst_structure_get_uint(s, "ssrc", &id);
  auto *codec = gst_structure_get_string(s, "encoding-name");
  const bool h264 = g_strcmp0(codec, "H264") == 0;
  const bool h265 = g_strcmp0(codec, "H265") == 0;
  const bool isVp9 = g_strcmp0(codec, "VP9") == 0;
  bool video = h264 || h265 || isVp9 || g_strcmp0(codec, "VP8") == 0;
  if (g_getenv("JITSI_NATIVE_VIDEO") &&
      g_strcmp0(gst_structure_get_string(s, "media"), "video") == 0) {
    g_printerr("video: incoming pad %s %d\n",
               h264    ? "h264"
               : h265  ? "h265"
               : isVp9 ? "vp9"
                       : "vp8",
               int(video));
    g_printerr("video: incoming pad has ssrc %d\n", int(id != 0));
  }
  const bool audio = g_strcmp0(codec, "OPUS") == 0;
  const bool checkTone = audio && g_object_get_data(G_OBJECT(rtc), "test-peer");
  g_autoptr(GstObject) parent = gst_object_get_parent(GST_OBJECT(rtc));
  if (!parent)
    return;
  try {
    std::string decode = "queue name=incoming ! ";
    if (video)
      decode += h264    ? avcDecoder()
                : h265  ? hevc + picture
                : isVp9 ? vp9Decoder() + picture
                        : vp8;
    else if (audio)
      decode += opus + (checkTone ? testSink : playbackSink);
    else
      decode += "fakesink sync=false async=false";
    // Automatic ghosting would claim both pads of an idle switchbin decoder
    auto *branch = parse(decode, true, false);
    g_autoptr(GstElement) input =
        gst_bin_get_by_name(GST_BIN(branch), "incoming");
    g_autoptr(GstPad) entry = gst_element_get_static_pad(input, "sink");
    gst_element_add_pad(branch, gst_ghost_pad_new("sink", entry));
    if (audio)
      filterOpusGaps(branch);
    if (video)
      samples(branch, "picture", new Context{ctx->events, id});
    else if (checkTone)
      listenForTone(branch, ctx->events);
    else if (audio)
      playback(branch, ctx->events, id,
               *static_cast<Mix *>(g_object_get_data(G_OBJECT(parent), "mix")));
    gst_bin_add(GST_BIN(parent), branch);
    g_autoptr(GstPad) sink = gst_element_get_static_pad(branch, "sink");
    if (!sink || gst_pad_link(pad, sink) != GST_PAD_LINK_OK ||
        !gst_element_sync_state_with_parent(branch))
      ctx->send("error", "GStreamer: не удалось подключить декодер");
    else if (video)
      (*ctx->events)->notify("video-rtp", id, "");
  } catch (const std::exception &e) {
    ctx->send("error", e.what());
  }
}

void ice(GstElement *, guint index, gchar *candidate, Context *ctx) {
  if (candidate && *candidate)
    (*ctx->events)->notify("ice", index, candidate);
}

void iceState(GstElement *rtc, GParamSpec *, Context *ctx) {
  GstWebRTCICEConnectionState state;
  g_object_get(rtc, "ice-connection-state", &state, nullptr);
  switch (state) {
  case GST_WEBRTC_ICE_CONNECTION_STATE_CHECKING:
    ctx->send("ice-checking");
    break;
  case GST_WEBRTC_ICE_CONNECTION_STATE_CONNECTED:
  case GST_WEBRTC_ICE_CONNECTION_STATE_COMPLETED:
    ctx->send("ice-ready");
    break;
  case GST_WEBRTC_ICE_CONNECTION_STATE_DISCONNECTED:
    ctx->send("ice-disconnected");
    break;
  case GST_WEBRTC_ICE_CONNECTION_STATE_FAILED:
    ctx->send("ice-failed");
    break;
  default:
    break;
  }
}

void state(GstElement *rtc, GParamSpec *, Context *ctx) {
  GstWebRTCPeerConnectionState state;
  GstWebRTCICEConnectionState ice;
  g_object_get(rtc, "connection-state", &state, "ice-connection-state", &ice,
               nullptr);
  if (state == GST_WEBRTC_PEER_CONNECTION_STATE_CONNECTED)
    ctx->send("connected");
  if (state == GST_WEBRTC_PEER_CONNECTION_STATE_DISCONNECTED)
    ctx->send("ice-disconnected");
  if (state == GST_WEBRTC_PEER_CONNECTION_STATE_FAILED)
    ctx->send(ice == GST_WEBRTC_ICE_CONNECTION_STATE_FAILED ? "ice-failed"
                                                            : "peer-failed");
}

void stop(GstElement *&pipeline) {
  if (!pipeline)
    return;
  gst_element_set_state(pipeline, GST_STATE_NULL);
  gst_clear_object(&pipeline);
}

void start(GstElement *pipeline) {
  if (gst_element_set_state(pipeline, GST_STATE_PLAYING) ==
      GST_STATE_CHANGE_FAILURE)
    throw std::runtime_error("Не удалось запустить GStreamer");
}

void description(GstElement *rtc, const char *action,
                 GstWebRTCSessionDescription *sdp) {
  g_autoptr(GstPromise) promise = gst_promise_new();
  g_signal_emit_by_name(rtc, action, sdp, promise);
  if (gst_promise_wait(promise) != GST_PROMISE_RESULT_REPLIED)
    throw std::runtime_error(action);
  auto *reply = gst_promise_get_reply(promise);
  if (reply && gst_structure_has_field(reply, "error")) {
    auto *error = static_cast<GError *>(
        g_value_get_boxed(gst_structure_get_value(reply, "error")));
    throw std::runtime_error(error->message);
  }
}

struct ScreenProfile {
  int width, height, bitrate;

  int target(bool h264, int percent) const {
    // Drop the extra HD detail budget on the first uplink backoff
    if (h264 && height >= 720 && percent > 80)
      percent += (percent - 80) * 5;
    return bitrate * percent / 100;
  }

  std::string caps(bool capture = false) const {
    // Let the scaler fit the window within both bounds on the I420 grid
    auto axis = [capture](int n) {
      return capture ? "(int)[2," + std::to_string(n) + ",2]"
                     : std::to_string(n);
    };
    return "video/x-raw,format=I420,width=" + axis(width) +
           ",height=" + axis(height) + ",pixel-aspect-ratio=1/1";
  }
};

ScreenProfile profile(uint32_t height) {
  if (height == 360)
    return {640, 360, 600000};
  if (height == 900)
    return {1600, 900, 1850000};
  if (height == 1080)
    return {1920, 1080, 2200000};
  return {1280, 720, 1500000};
}

// gst_parse cannot deserialize the GValueArray properties of vp8enc
void layerPair(GstElement *encoder, const char *name, int base, int upper) {
  GValue values[2]{};
  g_value_set_int(g_value_init(&values[0], G_TYPE_INT), base);
  g_value_set_int(g_value_init(&values[1], G_TYPE_INT), upper);
  GValueArray pair{2, values, 0};
  g_object_set(encoder, name, &pair, nullptr);
}

guint h264Bitrate(GstElement *encoder, int bps) {
  // OpenH264 takes bits/s, x264 and the hardware encoders take kbit/s.
  const auto *name = GST_OBJECT_NAME(gst_element_get_factory(encoder));
  return g_str_equal(name, "openh264enc") ? bps : bps / 1000;
}

void screenBitrate(GstElement *encoder, int bitrate) {
  if (!g_object_class_find_property(G_OBJECT_GET_CLASS(encoder),
                                    "target-bitrate")) {
    g_object_set(encoder, "bitrate", h264Bitrate(encoder, bitrate), nullptr);
    return;
  }
  // VP8 layer targets are cumulative
  g_object_set(encoder, "target-bitrate", bitrate, nullptr);
  layerPair(encoder, "temporal-scalability-target-bitrate", bitrate * 3 / 5,
            bitrate);
}

struct ScreenPacing {
#ifdef JITSI_NATIVE_TCP_QUEUE
  MediaSocket tcp;
#endif
  std::atomic<unsigned> deferred{0};
  std::atomic<gint64> blockedUs{0};
  std::atomic<unsigned> fps{30};
  std::atomic<int> losslessRate{0};
  std::atomic<int> packetRate{profile(0).bitrate};
  std::atomic<gint64> resume{0};
  gint64 start = 0, span = 0;
  guint64 frameBytes = 0, sent = 0;

  void encoded(gint64 now, guint64 bytes) {
    const int rate = losslessRate.load();
    if (!rate) {
      start = now;
      frameBytes = bytes;
      sent = 0;
      // Give a congested link two frame intervals to drain a keyframe
      const auto limit = fps.load();
      const auto interval = G_USEC_PER_SEC / limit;
      const auto cost = bytes * 8 * G_USEC_PER_SEC / packetRate.load();
      const auto intervals = limit < 30 ? 2 : 1;
      span = std::min<gint64>(intervals * interval, intervals * cost / 3);
      if (span > interval)
        resume = now + span;
      return;
    }
    // Drop captures before encoding and bound the pause after a keyframe
    const gint64 cost = bytes * 8 * G_USEC_PER_SEC / rate;
    resume =
        std::min(now + G_USEC_PER_SEC / 2, std::max(now, resume.load()) + cost);
  }
};

struct Motion {
  ScreenPacing &pacing;
  std::shared_ptr<ScreenShare> share = nullptr;
  GstElement *input = nullptr;
  gint64 blockedSince = 0;
  GstClockTime next = 0, fastUntil = 0, movingUntil = 0;
  guint8 previous[36][64]{};

  bool backlogged(int bytes, gint64 now) {
    // Reserve room for five RTP packets even at the lowest target
    if (bytes <= std::max(6000, pacing.packetRate.load() / 80)) {
      blockedSince = 0;
      return false;
    }
    ++pacing.deferred;
    if (!blockedSince)
      blockedSince = now;
    const auto elapsed = now - blockedSince;
    if (elapsed >= 100 * 1000 && elapsed > pacing.blockedUs.load())
      pacing.blockedUs = elapsed;
    return true;
  }

  unsigned fps(GstPad *pad, GstBuffer *buffer, GstClockTime pts) {
    g_autoptr(GstCaps) caps = gst_pad_get_current_caps(pad);
    GstVideoInfo info;
    GstVideoFrame frame{};
    if (!caps || !gst_video_info_from_caps(&info, caps) ||
        GST_VIDEO_INFO_COMP_DEPTH(&info, 0) != 8 ||
        GST_VIDEO_INFO_COMP_PSTRIDE(&info, 0) <= 0 ||
        !gst_video_frame_map(&frame, &info, buffer, GST_MAP_READ))
      return 30;
    // Sample a sparse grid before resizing, without retaining full frames
    int changed = 0;
    for (int y = 0; y < 36; ++y) {
      for (int x = 0; x < 64; ++x) {
        int c = GST_VIDEO_INFO_IS_RGB(&info) ? (x + y) % 3 : 0;
        auto *row = GST_VIDEO_FRAME_COMP_DATA(&frame, c) +
                    (2 * y + 1) * info.height / 72 *
                        GST_VIDEO_FRAME_COMP_STRIDE(&frame, c);
        auto pixel = row[(2 * x + 1) * info.width / 128 *
                         GST_VIDEO_FRAME_COMP_PSTRIDE(&frame, c)];
        changed += std::abs(int(pixel) - previous[y][x]) >= 10;
        previous[y][x] = pixel;
      }
    }
    gst_video_frame_unmap(&frame);
    if (!fastUntil || changed >= 64 * 36 / 16)
      fastUntil = pts + 600 * GST_MSECOND;
    if (changed)
      movingUntil = pts + 600 * GST_MSECOND;
    if (pts < fastUntil)
      return 30;
    if (pts >= movingUntil)
      return 8;
    return info.fps_n && info.fps_n <= 25LL * info.fps_d ? 25 : 20;
  }
};

struct Reports {
  guint ssrc = 0, sequence = 0;
  bool seen = false;
  int pending = -1;
  int clean = 0, age = 0;

  void receive(guint seq, guint8 loss) {
    if (seen) {
      // JVB can sign-extend the RTP sequence into the RTCP cycle count
      const guint delta = seq - sequence;
      const bool recent = age < 12 || pending >= 0;
      if (!delta || (recent && gint16(delta) <= 0))
        return;
      if (recent && gint32(delta) < 0 && g_getenv("JITSI_NATIVE_VIDEO"))
        g_printerr("video: RTCP sequence correction 1\n");
    }
    seen = true;
    sequence = seq;
    pending = std::max(pending, int(loss));
  }

  int tick() {
    int loss = std::exchange(pending, -1);
    if (loss >= 0) {
      clean = loss == 0 ? clean + 1 : 0;
      age = 0;
    } else if (++age >= 12) {
      clean = 0;
    }
    return loss;
  }
};

struct Uplink {
  QMutex lock;
  ScreenPacing pacing;
  Reports screen, audio;
  std::deque<std::pair<gint64, GstClockTime>> starts;
  GstClockTime nextKey = GST_CLOCK_TIME_NONE;
  gint64 encodeUs = 0;
  guint frames = 0;
  guint64 bytes = 0, peakBytes = 0;
  int height = 0;

  void receive(GstBuffer *buffer) {
    GstRTCPBuffer rtcp = GST_RTCP_BUFFER_INIT;
    if (!gst_rtcp_buffer_validate_reduced(buffer) ||
        !gst_rtcp_buffer_map(buffer, GST_MAP_READ, &rtcp))
      return;
    GstRTCPPacket packet;
    if (gst_rtcp_buffer_get_first_packet(&rtcp, &packet)) {
      do {
        const auto type = gst_rtcp_packet_get_type(&packet);
        if (type != GST_RTCP_TYPE_RR && type != GST_RTCP_TYPE_SR)
          continue;
        const auto count = gst_rtcp_packet_get_rb_count(&packet);
        if (gst_rtcp_packet_get_length(&packet) <
            (type == GST_RTCP_TYPE_RR ? 1u : 6u) + count * 6)
          continue;
        QMutexLocker guard(&lock);
        for (guint i = 0; i < count; ++i) {
          guint id, seq;
          guint8 loss;
          gst_rtcp_packet_get_rb(&packet, i, &id, &loss, nullptr, &seq, nullptr,
                                 nullptr, nullptr);
          if (id == screen.ssrc)
            screen.receive(seq, loss);
          if (id == audio.ssrc)
            audio.receive(seq, loss);
        }
      } while (gst_rtcp_packet_move_to_next(&packet));
    }
    gst_rtcp_buffer_unmap(&rtcp);
  }
};

void monitorEncoder(GstElement *encoder, Uplink *up, GstElement *wire) {
  if (wire) {
    auto pace = [](GstElement *, GstBuffer *packet, ScreenPacing *p) {
      if (!p->frameBytes)
        return;
      const auto offset =
          p->span * std::min(p->sent, p->frameBytes) / p->frameBytes;
      p->sent += gst_buffer_get_size(packet);
      const gint64 wait = p->start + gint64(offset) - g_get_monotonic_time();
      if (wait > 0)
        g_usleep(wait);
    };
    g_signal_connect(wire, "handoff", G_CALLBACK(+pace), &up->pacing);
  }
  for (auto *name : {"sink", "src"}) {
    g_autoptr(GstPad) pad = gst_element_get_static_pad(encoder, name);
    gst_pad_add_probe(
        pad, GST_PAD_PROBE_TYPE_BUFFER,
        [](GstPad *pad, GstPadProbeInfo *info, gpointer data) {
          auto *up = static_cast<Uplink *>(data);
          const auto now = g_get_monotonic_time();
          auto *buffer = GST_PAD_PROBE_INFO_BUFFER(info);
          QMutexLocker guard(&up->lock);
          if (GST_PAD_IS_SINK(pad)) {
            // Hardware encoders can have several frames in flight
            if (up->starts.size() >= 16 ||
                GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_DISCONT))
              up->starts.clear();
            const auto pts = GST_BUFFER_PTS(buffer);
            up->starts.emplace_back(now, pts);
            g_autoptr(GstCaps) caps = gst_pad_get_current_caps(pad);
            if (caps)
              gst_structure_get_int(gst_caps_get_structure(caps, 0), "height",
                                    &up->height);
            // A 120-frame GOP can strand an idle viewer for 30 seconds
            if (GST_CLOCK_TIME_IS_VALID(pts) && pts >= up->nextKey) {
              up->nextKey = pts + GST_SECOND;
              guard.unlock();
              gst_pad_send_event(pad,
                                 gst_video_event_new_downstream_force_key_unit(
                                     GST_CLOCK_TIME_NONE, GST_CLOCK_TIME_NONE,
                                     GST_CLOCK_TIME_NONE, TRUE, 0));
            }
          } else {
            const auto bytes = gst_buffer_get_size(buffer);
            up->pacing.encoded(now, bytes);
            up->peakBytes = std::max<guint64>(up->peakBytes, bytes);
            up->bytes += bytes;
            up->frames++;
            if (!up->starts.empty()) {
              const auto [start, pts] = up->starts.front();
              up->encodeUs += now - start;
              up->starts.pop_front();
              if (!GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_DELTA_UNIT) &&
                  GST_CLOCK_TIME_IS_VALID(pts) && !up->pacing.losslessRate)
                up->nextKey = pts + 4 * GST_SECOND;
            }
          }
          return GST_PAD_PROBE_OK;
        },
        up, nullptr);
  }
}

const char *raw(bool video, bool stereo) {
  return video ? "video/x-raw,format=I420,width=640,height=360,framerate=24/1"
         : stereo
             ? pcm.c_str()
             : "audio/"
               "x-raw,format=S16LE,channels=1,rate=48000,layout=interleaved";
}
} // namespace

struct MediaData {
  EventsPtr events;
  Mix mix;
  Uplink up;
  int percent = 100, cooldown = 0, recovery = 0, lastLoss = -1;
  int uplink = 100, viewers = 100;
  bool redundant = true;
  gint64 sampleTime = 0;
  QString codec;
  bool stereo = false;
  bool noiseSuppression = false;
  std::string micSource;
  guint opusRate = 0;
  bool tcpLimited = false;
  uint32_t requestedHeight = 0;
  guint red = 0;
  guint opusPt = 0;
  GstElement *pipeline = gst_pipeline_new(nullptr);
  GstElement *rtc = gst_element_factory_make("webrtcbin", "rtc");
  GstElement *input[3]{};
  GstElement *devices[3]{};
  ScreenProfile screen = profile(0);
  guint h264 = 0;
  guint extraVp8 = 0;
  guint extraH264 = 0;
  guint receiveLevel = 0;
  guint desktopPt = 0;
  bool h265 = false;
  bool lossless = false;
  std::string avcEncoder;
  bool openCamera = false;
  void applyScreenRate(GstElement *encoder) {
    const int rate = screen.target(h264, percent);
    up.pacing.packetRate = rate;
    if (lossless)
      up.pacing.losslessRate = rate;
    else
      screenBitrate(encoder, rate);
  }
  ~MediaData() {
    for (auto *&dev : devices)
      stop(dev);
    stop(pipeline);
    stop(mix.output);
    for (auto *&src : input)
      gst_clear_object(&src);
    QMutexLocker lock(&framesLock);
    frames.clear();
    previews.clear();
  }
};

void init_gst() { gst_init(nullptr, nullptr); }

QImage video_frame(quint32 id, QSize requested) {
  QMutexLocker lock(&framesLock);
  const auto sample = previews.value(id);
  if (!sample)
    return frames.value(id);
  lock.unlock();

  GstVideoInfo info;
  if (!gst_video_info_from_caps(&info, gst_sample_get_caps(sample.get())))
    return {};
  const QSize original(info.width, info.height);
  QSize size = original;
  if (!requested.isEmpty())
    size.scale(original.boundedTo(requested), Qt::KeepAspectRatio);
  QImage image(size, QImage::Format_RGB32);
  if (image.isNull())
    return {};
  GstVideoFrame src{}, dst{};
  gst_video_info_set_format(&dst.info, GST_VIDEO_FORMAT_BGRx, size.width(),
                            size.height());
  dst.data[0] = image.bits();
  if (!gst_video_frame_map(&src, &info, gst_sample_get_buffer(sample.get()),
                           GST_MAP_READ))
    return {};
  auto convert = [](const GstVideoFrame &in, GstVideoFrame &out) {
    out.info.fps_n = in.info.fps_n;
    out.info.fps_d = in.info.fps_d;
    auto *options =
        gst_structure_new("preview", GST_VIDEO_CONVERTER_OPT_RESAMPLER_METHOD,
                          GST_TYPE_VIDEO_RESAMPLER_METHOD,
                          GST_VIDEO_RESAMPLER_METHOD_LINEAR, nullptr);
    auto *converter = gst_video_converter_new(&in.info, &out.info, options);
    if (!converter)
      return false;
    gst_video_converter_frame(converter, &in, &out);
    gst_video_converter_free(converter);
    return true;
  };
  bool ok;
  if (size == original) {
    ok = convert(src, dst);
  } else {
    // Scale the planar data first to limit RGB conversion to preview pixels
    GstVideoFrame small{};
    gst_video_info_set_format(&small.info, GST_VIDEO_FORMAT_I420, size.width(),
                              size.height());
    small.info.colorimetry = info.colorimetry;
    small.info.chroma_site = info.chroma_site;
    QByteArray data(small.info.size, Qt::Uninitialized);
    for (int i = 0; i < 3; ++i)
      small.data[i] = data.data() + small.info.offset[i];
    ok = convert(src, small) && convert(small, dst);
  }
  gst_video_frame_unmap(&src);
  return ok ? image : QImage{};
}

std::unique_ptr<Media> new_media(rust::Box<Events> events,
                                 AudioOptions options) {
  return std::make_unique<Media>(std::move(events), options);
}

Media::Media(rust::Box<Events> events, AudioOptions options)
    : d(std::make_unique<MediaData>()) {
  d->events = std::make_shared<rust::Box<Events>>(std::move(events));
  filters(options.echo_cancel, options.noise_suppression);
  g_object_set_data(G_OBJECT(d->pipeline), "mix", &d->mix);
  if (!d->rtc)
    return;
  gst_bin_add(GST_BIN(d->pipeline), d->rtc);
  g_object_set(d->rtc, "bundle-policy", GST_WEBRTC_BUNDLE_POLICY_MAX_BUNDLE,
               "latency", AudioRecovery::normalMs, nullptr);
  watch(d->pipeline, d->events, 3);
  connect(d->rtc, "pad-added", G_CALLBACK(received), new Context{d->events, 0});
  connect(d->rtc, "on-ice-candidate", G_CALLBACK(ice),
          new Context{d->events, 0});
  connect(d->rtc, "notify::ice-connection-state", G_CALLBACK(iceState),
          new Context{d->events, 0});
  connect(d->rtc, "notify::connection-state", G_CALLBACK(state),
          new Context{d->events, 0});
}
Media::~Media() = default;

bool Media::enable_desktop(uint8_t pt, bool h265, bool send) try {
  if (pt < 96 || pt > 127)
    return false;
  const auto &decoder = h265 ? hevc : vp9Decoder();
  if (send) {
    if (!checkDesktop(h265 ? hevcScreen : vp9Screen, decoder,
                      profile(1080).caps()))
      return false;
  } else {
    g_autoptr(GstElement) test = parse(decoder, true);
  }
  d->desktopPt = pt;
  d->h265 = h265;
  d->lossless = send;
  return true;
} catch (const std::runtime_error &) {
  return false;
}

bool Media::receive_h264(uint8_t pt, uint8_t level) {
  if (pt < 96 || pt > 127 || (level != 31 && level != 40) ||
      avcDecoder().empty())
    return false;
  d->extraH264 = pt;
  d->receiveLevel = level;
  return true;
}

bool Media::enable_h264(uint8_t level, uint8_t extra_vp8) {
  if (level != 31 && level != 40)
    return false;
  if (avcDecoder().empty() || !hasElements({"rtph264pay"}))
    return false;
  const bool openCamera = !hasElements({"x264enc"});
  if (openCamera && !hasElements({"openh264enc"}))
    return false;
  const auto largest = profile(level == 40 ? 1080 : 720);
  // Only select an encoder that returns a decoded frame after RTP
  for (auto *candidate :
       {"nvh264enc preset=p5 tune=low-latency rc-mode=cbr zerolatency=true "
        "gop-size=120",
        "vah264enc rate-control=cbr key-int-max=120 b-frames=0 cabac=false "
        "dct8x8=false",
        "x264enc tune=zerolatency speed-preset=veryfast threads=3 "
        "key-int-max=120 vbv-buf-capacity=350 qp-min=20",
        "openh264enc rate-control=bitrate complexity=low multi-thread=3 "
        "gop-size=120"}) {
    std::string encoder(candidate);
    g_autoptr(GstElement) element = gst_element_factory_make(
        encoder.substr(0, encoder.find(' ')).c_str(), nullptr);
    if (!element)
      continue;
    if (encoder.rfind("nvh264enc", 0) == 0 &&
        g_object_class_find_property(G_OBJECT_GET_CLASS(element),
                                     "vbv-buffer-size"))
      encoder += " vbv-buffer-size=" +
                 std::to_string(largest.target(true, 100) / 5000);
    const std::string path =
        encoder.rfind("x264enc", 0) == 0 || encoder.rfind("openh264enc", 0) == 0
            ? encoder
            : "videoconvert ! video/x-raw,format=NV12 ! " + encoder;
    const std::string profileCaps =
        " ! video/x-h264,profile=constrained-baseline,"
        "stream-format=byte-stream,alignment=au";
    const auto test =
        std::string("videotestsrc num-buffers=1 ! ") + largest.caps() +
        ",framerate=30/1 ! " + path + " bitrate=" +
        std::to_string(h264Bitrate(element, largest.target(true, 100))) +
        profileCaps + avcPay + " mtu=1200 ! " + avcDecoder();
    g_autoptr(GError) error = nullptr;
    g_autoptr(GstElement) pipe = gst_parse_launch(test.c_str(), &error);
    if (!pipe || error)
      continue;
    g_autoptr(GstElement) sink = gst_bin_get_by_name(GST_BIN(pipe), "picture");
    g_autoptr(GstSample) frame = nullptr;
    if (gst_element_set_state(pipe, GST_STATE_PLAYING) !=
        GST_STATE_CHANGE_FAILURE)
      frame =
          gst_app_sink_try_pull_sample(GST_APP_SINK(sink), 1500 * GST_MSECOND);
    gst_element_set_state(pipe, GST_STATE_NULL);
    if (!frame)
      continue;
    d->avcEncoder = path + " name=screenencoder" + profileCaps;
    d->openCamera = openCamera;
    d->h264 = level;
    d->extraVp8 = extra_vp8;
    return true;
  }
  return false;
}

void Media::volume(uint32_t ssrc, uint32_t percent) {
  QMutexLocker guard(&d->mix.lock);
  const double level = std::min(percent, 200u) / 100.0;
  d->mix.levels[ssrc] = level;
  if (auto gain = d->mix.inputs.value(ssrc).gain)
    g_object_set(gain, "volume", level, nullptr);
}

void Media::track(bool video, uint8_t pt, uint32_t ssrc, uint32_t opus_bitrate,
                  bool stereo, uint8_t red) {
  if (!d->rtc)
    throw std::runtime_error("Не найден webrtcbin");
  if (!video) {
    d->up.audio.ssrc = ssrc;
    d->opusRate = opus_bitrate;
    d->stereo = stereo;
    d->red = red;
    d->opusPt = pt;
    if (red) {
      auto added = [](GstBin *, GstBin *, GstElement *child, gpointer payload) {
        auto *factory = gst_element_get_factory(child);
        if (!factory || !g_str_equal(GST_OBJECT_NAME(factory), "rtpredenc"))
          return;
        auto configure = [](GObject *enc, GParamSpec *, gpointer payload) {
          gint pt = -1;
          g_object_get(enc, "pt", &pt, nullptr);
          g_object_set(enc, "distance",
                       pt == GPOINTER_TO_INT(payload) ? 1u : 0u, nullptr);
        };
        g_signal_connect(child, "notify::pt", G_CALLBACK(+configure), payload);
        configure(G_OBJECT(child), nullptr, payload);
      };
      g_signal_connect(d->rtc, "deep-element-added", G_CALLBACK(+added),
                       GINT_TO_POINTER(red));
    }
  }
  std::string caps =
      std::string("application/x-rtp,media=") +
      (video && d->h264 ? "video,encoding-name=H264,clock-rate=90000"
       : video          ? "video,encoding-name=VP8,clock-rate=90000"
                        : "audio,encoding-name=OPUS,clock-rate=48000") +
      ",payload=(int)" + std::to_string(pt);
  auto encode = [&](unsigned channel, uint32_t id) {
    std::string src =
        channel == 2 ? "appsrc name=desktop" : "appsrc name=input";
    src += " is-live=true do-timestamp=true format=time leaky-type=downstream ";
    src += video ? "max-bytes=0 max-buffers=2" : "max-time=120000000";
    if (channel != 2)
      src += std::string(" caps=\"") + raw(video, d->stereo) + "\"";
    src += " ! ";
    const bool exact = channel == 2 && d->lossless;
    if (exact) {
      src += d->h265 ? hevcScreen : vp9Screen;
    } else if (video && d->h264) {
      if (channel == 2) {
        src += d->avcEncoder;
      } else if (d->openCamera) {
        src += "openh264enc name=cameraencoder bitrate=700000 gop-size=48 "
               "rate-control=bitrate complexity=low multi-thread=2 ! "
               "video/x-h264,profile=constrained-baseline";
      } else {
        src += "x264enc name=cameraencoder bitrate=700 key-int-max=48 "
               "tune=zerolatency "
               "speed-preset=veryfast threads=2 ! "
               "video/x-h264,profile=constrained-baseline";
      }
      src += avcPay;
    } else if (video) {
      src += "vp8enc deadline=1 cpu-used=6 threads=3 ";
      if (channel == 2) {
        // The bridge can omit frames that change no decoder state
        src += "name=screenencoder keyframe-max-dist=120 static-threshold=100 "
               "end-usage=cbr min-quantizer=28 buffer-size=2000 "
               "buffer-initial-size=2000 buffer-optimal-size=2000 "
               "temporal-scalability-number-layers=2 "
               "temporal-scalability-periodicity=2 "
               "temporal-scalability-layer-flags=<no-upd-golden+no-upd-alt,"
               "no-upd-last+no-upd-golden+no-upd-alt+no-upd-entropy> "
               "temporal-scalability-layer-sync-flags=<false,true>";
      } else {
        src += "name=cameraencoder keyframe-max-dist=48 target-bitrate=700000";
      }
      src += " ! rtpvp8pay picture-id-mode=15-bit";
    } else {
      // Derive the Opus clock from samples, not capture callback jitter
      src += "opusenc name=micencoder perfect-timestamp=true bitrate=" +
             std::to_string(opus_bitrate) +
             (red ? " max-payload-size=550" : "") +
             " inband-fec=true packet-loss-percentage=5 ! rtpopuspay";
    }
    src += " pt=" + std::to_string(exact ? d->desktopPt : pt) +
           " ssrc=" + std::to_string(id);
    // Leave room for SRTP and tunnels before the video paths join
    if (channel == 2 && !exact)
      src += " mtu=1200 ! identity name=screenwire";
    else if (video)
      src += " mtu=1200 ! identity sleep-time=90 signal-handoffs=false";
    return src;
  };
  std::string pipeline = encode(video, ssrc);
  if (video)
    pipeline += " ! rtpfunnel name=streams";
  pipeline += " ! capsfilter caps=\"" + caps + "\"";
  if (video)
    pipeline += " " + encode(2, ~ssrc) + " ! streams.";
  auto *encoder = parse(pipeline, true);
  d->input[video] = gst_bin_get_by_name(GST_BIN(encoder), "input");
  if (video) {
    d->input[2] = gst_bin_get_by_name(GST_BIN(encoder), "desktop");
    g_autoptr(GstElement) screen =
        gst_bin_get_by_name(GST_BIN(encoder), "screenencoder");
    if (!d->h264 && !d->lossless) {
      layerPair(screen, "temporal-scalability-layer-id", 0, 1);
      layerPair(screen, "temporal-scalability-rate-decimator", 2, 1);
    }
    gst_video_encoder_set_min_force_key_unit_interval(GST_VIDEO_ENCODER(screen),
                                                      250 * GST_MSECOND);
    // Let the next capture through for a new viewer or a receiver's PLI
    g_autoptr(GstPad) output = gst_element_get_static_pad(screen, "src");
    gst_pad_add_probe(
        output, GST_PAD_PROBE_TYPE_EVENT_UPSTREAM,
        [](GstPad *, GstPadProbeInfo *info, gpointer input) {
          if (gst_video_event_is_force_key_unit(GST_PAD_PROBE_INFO_EVENT(info)))
            g_object_set_data(G_OBJECT(input), "screen-refresh",
                              GINT_TO_POINTER(1));
          return GST_PAD_PROBE_OK;
        },
        d->input[2], nullptr);
    d->applyScreenRate(screen);
    d->up.screen.ssrc = ~ssrc;
    d->codec = d->lossless ? (d->h265 ? QStringLiteral("HEVC / NVENC lossless")
                                      : QStringLiteral("VP9 lossless"))
               : d->h264 ? QStringLiteral("H.264 / ") +
                               GST_OBJECT_NAME(gst_element_get_factory(screen))
                         : QStringLiteral("VP8");
    if (d->h264 && g_getenv("JITSI_NATIVE_VIDEO"))
      g_printerr("video: screen encoder %s\n",
                 GST_OBJECT_NAME(gst_element_get_factory(screen)));
    g_autoptr(GstElement) wire =
        gst_bin_get_by_name(GST_BIN(encoder), "screenwire");
    monitorEncoder(screen, &d->up, wire);
  }
  gst_bin_add(GST_BIN(d->pipeline), encoder);
  g_autoptr(GstPad) sink = gst_element_request_pad_simple(d->rtc, "sink_%u");
  g_autoptr(GstPad) source = gst_element_get_static_pad(encoder, "src");
  if (!sink || gst_pad_link(source, sink) != GST_PAD_LINK_OK)
    throw std::runtime_error("WebRTC: проверьте наличие плагина nice");
  g_autoptr(GstWebRTCRTPTransceiver) transceiver = nullptr;
  g_object_get(sink, "transceiver", &transceiver, nullptr);
  if (video)
    g_object_set(transceiver, "do-nack", TRUE, nullptr);
  caps += ",ssrc=(uint)" + std::to_string(ssrc);
  if (video && d->extraH264)
    caps +=
        ";application/"
        "x-rtp,media=video,encoding-name=H264,clock-rate=90000,payload=(int)" +
        std::to_string(d->extraH264);
  if (video && (d->h264 || d->extraH264))
    caps += std::string(
                ",packetization-mode=(string)1,profile-level-id=(string)42e0") +
            (d->h264 == 40 || d->receiveLevel == 40 ? "28" : "1f");
  if (video && d->extraVp8)
    caps +=
        ";application/"
        "x-rtp,media=video,encoding-name=VP8,clock-rate=90000,payload=(int)" +
        std::to_string(d->extraVp8);
  if (video && d->desktopPt)
    caps += std::string(";application/x-rtp,media=video,encoding-name=") +
            (d->h265 ? "H265" : "VP9") + ",clock-rate=90000,payload=(int)" +
            std::to_string(d->desktopPt);
  g_autoptr(GstCaps) pref = gst_caps_from_string(caps.c_str());
  g_object_set(transceiver, "codec-preferences", pref, nullptr);
}

static void setRemote(GstElement *rtc, rust::Str offer, GstWebRTCSDPType type) {
  GstSDPMessage *msg = nullptr;
  gst_sdp_message_new(&msg);
  g_autoptr(GstWebRTCSessionDescription) remote =
      gst_webrtc_session_description_new(type, msg);
  if (gst_sdp_message_parse_buffer(
          reinterpret_cast<const guint8 *>(offer.data()), offer.size(), msg) !=
      GST_SDP_OK)
    throw std::runtime_error("Ошибка разбора SDP");
  description(rtc, "set-remote-description", remote);
}

static rust::String localSdp(MediaData *data, const char *action,
                             const char *key) {
  auto *rtc = data->rtc;
  g_autoptr(GstPromise) promise = gst_promise_new();
  g_signal_emit_by_name(rtc, action, nullptr, promise);
  g_autoptr(GstWebRTCSessionDescription) answer = nullptr;
  if (gst_promise_wait(promise) != GST_PROMISE_RESULT_REPLIED ||
      !gst_structure_get(gst_promise_get_reply(promise), key,
                         GST_TYPE_WEBRTC_SESSION_DESCRIPTION, &answer, nullptr))
    throw std::runtime_error("Не удалось создать SDP");
  // The funnel exposes only the primary codec on the transceiver
  if (data->red || data->desktopPt || data->extraVp8 || data->extraH264) {
    auto red = std::to_string(data->red);
    auto opus = std::to_string(data->opusPt);
    for (guint i = 0; i < gst_sdp_message_medias_len(answer->sdp); ++i) {
      auto *m =
          const_cast<GstSDPMedia *>(gst_sdp_message_get_media(answer->sdp, i));
      for (auto secondary :
           {data->extraVp8, data->extraH264, data->desktopPt}) {
        if (!secondary || g_strcmp0(gst_sdp_media_get_media(m), "video") != 0)
          continue;
        const auto pt = std::to_string(secondary);
        bool present = false;
        for (guint j = 0; j < gst_sdp_media_formats_len(m); j++)
          present |= pt == gst_sdp_media_get_format(m, j);
        if (!present) {
          gst_sdp_media_add_format(m, pt.c_str());
          const auto *codec = secondary == data->extraVp8    ? "VP8"
                              : secondary == data->extraH264 ? "H264"
                              : data->h265                   ? "H265"
                                                             : "VP9";
          gst_sdp_media_add_attribute(m, "rtpmap",
                                      (pt + " " + codec + "/90000").c_str());
          if (secondary == data->extraH264)
            gst_sdp_media_add_attribute(
                m, "fmtp",
                (pt + " packetization-mode=1;profile-level-id=42e0" +
                 (data->receiveLevel == 40 ? "28" : "1f"))
                    .c_str());
          if (secondary == data->desktopPt)
            gst_sdp_media_add_attribute(
                m, "fmtp",
                (pt + (data->h265 ? " profile-id=1;tier-flag=0;level-id=120"
                                  : " profile-id=0"))
                    .c_str());
          g_autoptr(GstWebRTCSessionDescription) remote = nullptr;
          g_object_get(rtc, "pending-remote-description", &remote, nullptr);
          if (remote) {
            const auto *offered = gst_sdp_message_get_media(remote->sdp, i);
            const auto prefix = pt + " ";
            for (guint n = 0; n < gst_sdp_media_attributes_len(offered); ++n) {
              const auto *attr = gst_sdp_media_get_attribute(offered, n);
              if (g_str_equal(attr->key, "rtcp-fb") && attr->value &&
                  g_str_has_prefix(attr->value, prefix.c_str()))
                gst_sdp_media_add_attribute(m, attr->key, attr->value);
            }
          }
        }
      }
      if (!data->red || g_strcmp0(gst_sdp_media_get_media(m), "audio") != 0)
        continue;
      gst_sdp_media_add_format(m, red.c_str());
      gst_sdp_media_add_attribute(m, "rtpmap", (red + " red/48000/2").c_str());
      gst_sdp_media_add_attribute(m, "fmtp",
                                  (red + " " + opus + "/" + opus).c_str());
    }
  }
  description(rtc, "set-local-description", answer);
  g_autofree gchar *text = gst_sdp_message_as_text(answer->sdp);
  return rust::String(text);
}

static GstWebRTCICETransport *bundleTransport(GstElement *rtc) {
  g_autoptr(GstWebRTCRTPTransceiver) transceiver = nullptr;
  g_autoptr(GstWebRTCRTPSender) sender = nullptr;
  g_autoptr(GstWebRTCDTLSTransport) dtls = nullptr;
  GstWebRTCICETransport *transport = nullptr;
  g_signal_emit_by_name(rtc, "get-transceiver", 0, &transceiver);
  if (transceiver)
    g_object_get(transceiver, "sender", &sender, nullptr);
  if (sender)
    g_object_get(sender, "transport", &dtls, nullptr);
  if (dtls)
    g_object_get(dtls, "transport", &transport, nullptr);
  return transport;
}

rust::String Media::negotiate(rust::Str offer, bool loopback) {
  if (loopback) {
    // libnice skips loopback when it finds a regular network interface.
    g_autoptr(GstWebRTCICE) ice = nullptr;
    g_object_get(d->rtc, "ice-agent", &ice, nullptr);
    gboolean added = FALSE;
    if (ice)
      g_signal_emit_by_name(ice, "add-local-ip-address", "127.0.0.1", &added);
    if (!added)
      throw std::runtime_error("Не удалось настроить локальный адрес ICE");
  }
  start(d->pipeline);
  setRemote(d->rtc, offer, GST_WEBRTC_SDP_TYPE_OFFER);
  auto answer = localSdp(d.get(), "create-answer", "answer");
  // All bundled streams can deliver keyframes to the same socket at once
  g_autoptr(GstWebRTCICETransport) transport = bundleTransport(d->rtc);
  if (transport && g_object_class_find_property(G_OBJECT_GET_CLASS(transport),
                                                "receive-buffer-size"))
    g_object_set(transport, "receive-buffer-size", 1024 * 1024, nullptr);
  // MAX_BUNDLE carries all incoming receiver reports on the first transport
  g_autoptr(GstElement) rtp = gst_bin_get_by_name(GST_BIN(d->rtc), "rtpbin");
  if (rtp) {
    GstWebRTCICETransportPolicy policy;
    g_object_get(d->rtc, "ice-transport-policy", &policy, nullptr);
    watchJitter(rtp, policy == GST_WEBRTC_ICE_TRANSPORT_POLICY_RELAY);
  }
  if (rtp && d->input[1]) {
    // At startup the audio-only bandwidth estimate can defer NACK past playout
    g_autoptr(GObject) session = nullptr;
    g_signal_emit_by_name(rtp, "get-internal-session", 0u, &session);
    if (session)
      g_object_set(session, "rtcp-fraction", 128000.0, nullptr);
  }
  g_autoptr(GstPad) pad =
      rtp ? gst_element_get_static_pad(rtp, "recv_rtcp_sink_0") : nullptr;
  if (pad)
    gst_pad_add_probe(
        pad, GST_PAD_PROBE_TYPE_BUFFER,
        [](GstPad *, GstPadProbeInfo *info, gpointer data) {
          static_cast<Uplink *>(data)->receive(GST_PAD_PROBE_INFO_BUFFER(info));
          return GST_PAD_PROBE_OK;
        },
        &d->up, nullptr);
  return answer;
}

rust::String Media::test_offer() {
  g_object_set_data(G_OBJECT(d->rtc), "test-peer", GINT_TO_POINTER(1));
  g_autoptr(GstElement) rtp = gst_bin_get_by_name(GST_BIN(d->rtc), "rtpbin");
  watchJitter(rtp, false);
  start(d->pipeline);
  return localSdp(d.get(), "create-offer", "offer");
}

void Media::answer(rust::Str sdp) {
  setRemote(d->rtc, sdp, GST_WEBRTC_SDP_TYPE_ANSWER);
}

void Media::candidate(uint32_t index, rust::Str value) {
  g_signal_emit_by_name(d->rtc, "add-ice-candidate", index,
                        std::string(value).c_str());
}

void Media::ice_server(rust::Str uri, bool relay_only) {
  if (!d->rtc)
    throw std::runtime_error("Не найден webrtcbin");
  if (relay_only)
    g_object_set(d->rtc, "ice-transport-policy",
                 GST_WEBRTC_ICE_TRANSPORT_POLICY_RELAY, nullptr);
  auto server = std::string(uri);
  if (server.rfind("stun:", 0) == 0)
    g_object_set(d->rtc, "stun-server", server.c_str(), nullptr);
  else {
    gboolean added = FALSE;
    g_signal_emit_by_name(d->rtc, "add-turn-server", server.c_str(), &added);
    if (!added && relay_only)
      throw std::runtime_error("Не удалось настроить TURN");
  }
}

void Media::capture(bool video, bool enabled) {
#ifdef Q_OS_MACOS
  source(video, enabled, video ? "avfvideosrc" : "osxaudiosrc name=micDevice");
#else
  source(video, enabled, video ? "v4l2src" : "autoaudiosrc");
#endif
}

void Media::refresh_screen() {
  if (!d->devices[2])
    return;
  g_autoptr(GstElement) encoder =
      gst_bin_get_by_name(GST_BIN(d->pipeline), "screenencoder");
  g_autoptr(GstPad) output = gst_element_get_static_pad(encoder, "src");
  gst_pad_send_event(output, gst_video_event_new_upstream_force_key_unit(
                                 GST_CLOCK_TIME_NONE, TRUE, 0));
}

void Media::quality(uint32_t height) {
  d->requestedHeight = height;
  if (d->tcpLimited)
    height = 360;
  const auto next = profile(d->h264 == 31 ? std::min(height, 720u) : height);
  if (d->screen.bitrate == next.bitrate)
    return;
  d->screen = next;
  if (d->input[2]) {
    g_autoptr(GstElement) encoder =
        gst_bin_get_by_name(GST_BIN(d->pipeline), "screenencoder");
    d->applyScreenRate(encoder);
  }
  if (d->devices[2]) {
    g_autoptr(GstElement) filter =
        gst_bin_get_by_name(GST_BIN(d->devices[2]), "screenformat");
    g_autoptr(GstCaps) caps = gst_caps_from_string(next.caps(true).c_str());
    g_object_set(filter, "caps", caps, nullptr);
  }
}

void Media::filters(bool echo, bool noise) {
  if ((echo || noise) && !hasElements({"webrtcdsp"})) {
    (*d->events)
        ->notify("audio-warning", 0,
                 "Фильтры микрофона недоступны. Не найден webrtcdsp.");
    echo = noise = false;
  } else if (echo && !hasElements({"webrtcechoprobe", "audiobuffersplit"})) {
    (*d->events)
        ->notify("audio-warning", 0,
                 "Эхоподавление недоступно. Проверьте webrtcechoprobe "
                 "и audiobuffersplit.");
    echo = false;
  }
  if (bool(d->mix.echo) == echo && d->noiseSuppression == noise)
    return;
  // Stop callbacks that borrow Echo before releasing the old reference.
  const bool active = d->devices[0] != nullptr;
  stop(d->devices[0]);
  if (bool(d->mix.echo) != echo)
    std::atomic_store(&d->mix.echo, echo ? std::make_shared<Echo>() : nullptr);
  d->noiseSuppression = noise;
  if (active)
    source(0, true, d->micSource);
}

void Media::update_audio(AudioChange change) {
  if (change.input)
    switch_audio(d->devices[0], true);
  if (change.output) {
    QMutexLocker guard(&d->mix.lock);
    auto *output = d->mix.output;
    if (!output || d->mix.inputs.isEmpty())
      return;
#ifdef Q_OS_MACOS
    switch_audio(output, false);
#else
    gst_element_set_state(output, GST_STATE_NULL);
    gst_element_set_state(output, GST_STATE_PLAYING);
#endif
  }
}

void Media::recalculate_latency() {
  if (!gst_bin_recalculate_latency(GST_BIN(d->pipeline)))
    g_warning("GStreamer: не удалось согласовать задержку воспроизведения");
}

bool Media::adapt(uint8_t viewer_limit, bool try_udp) {
  adaptJitter(GST_BIN(d->rtc), **d->events);
  auto &pacing = d->up.pacing;
  const auto blockedUs = pacing.blockedUs.exchange(0);
  const bool congested = blockedUs > 0;
  const auto deferred = pacing.deferred.exchange(0);
  auto &uplink = d->uplink;
  bool fast = false, stalled = false;
#ifdef JITSI_NATIVE_TCP_QUEUE
  if (d->devices[2]) {
    const int next = d->screen.target(d->h264, std::min(100, uplink + 10));
    const int extra = next - d->screen.target(d->h264, uplink);
    const int pending =
        pacing.tcp.refresh(GST_BIN(d->rtc), blockedUs, deferred ? 0 : extra);
    const auto &tcp = pacing.tcp.feedback;
    if (pending >= 0 && g_getenv("JITSI_NATIVE_VIDEO")) {
      g_printerr("video: screen TCP unsent bytes %d\n", pending);
      if (tcp.ackedKbps >= 0) {
        g_printerr("video: screen TCP acked kbps %d\n", tcp.ackedKbps);
        g_printerr("video: screen TCP retransmit percent %d\n", tcp.retries);
      }
    }
    stalled = tcp.stalled;
    fast = tcp.fast && !d->tcpLimited;
  } else {
    pacing.tcp.feedback = {};
  }
#endif
  if (deferred && g_getenv("JITSI_NATIVE_VIDEO"))
    g_printerr("video: screen deferred %u\n", deferred);
  if (stalled && try_udp) {
    (*d->events)->notify("tcp-stalled", 1, "");
    return d->lastLoss >= 0;
  }
  bool redundant = d->redundant;
  {
    QMutexLocker guard(&d->up.lock);
    auto &video = d->up.screen;
    auto &audio = d->up.audio;
    int loss = video.tick();
    int sound = audio.tick();
    if (g_getenv("JITSI_NATIVE_VIDEO")) {
      if (loss >= 0 && d->devices[2])
        g_printerr("video: screen uplink loss %d\n",
                   qRound(loss * 100.0 / 256));
      if (sound >= 0 && d->devices[0])
        g_printerr("video: audio uplink loss %d\n",
                   qRound(sound * 100.0 / 256));
    }
    if (loss >= 0)
      d->lastLoss = loss;
    if (video.age >= 12)
      d->lastLoss = -1;
    if (d->cooldown)
      --d->cooldown;
    if (d->recovery)
      --d->recovery;
    // RTCP reports loss in units of 1/256
    if (!d->devices[2]) {
      uplink = 100;
      d->lastLoss = -1;
      d->cooldown = d->recovery = 0;
      video.clean = 0;
    } else if (congested || loss >= 8 || (d->devices[0] && sound >= 8)) {
      video.clean = 0;
      if (blockedUs >= 3 * G_USEC_PER_SEC) {
        uplink = 20;
        d->cooldown = 3;
      } else if (!d->cooldown) {
        uplink = std::max(20, uplink * 4 / 5);
        d->cooldown = loss * 100 >= 8 * 256 ? 2 : 3;
      }
    } else if (loss == 0 && video.clean >= 3 && !d->cooldown && !d->recovery &&
               !deferred && uplink < 100) {
      fast = fast && (!d->devices[0] || audio.clean >= 3);
      uplink = std::min(100, uplink + (fast ? 10 : 5));
      d->recovery = fast ? 1 : 2;
    }
    if (sound > 0 || audio.age >= 12 || !d->devices[0])
      redundant = true;
    else if (audio.clean >= 5)
      redundant = false;
  }
  // Clean reports from the bridge cannot clear a viewer's downstream loss
  const int limit = std::clamp<int>(viewer_limit, 20, 100);
  d->viewers = d->devices[2] ? std::min(limit, d->viewers + 5) : limit;
  const int percent = std::min(uplink, d->viewers);
  // Audio and camera still fill the same TURN socket while capture is gated
  const bool limited = d->tcpLimited ? uplink < 40 : congested && uplink <= 20;
  if (limited != d->tcpLimited) {
    d->tcpLimited = limited;
    g_autoptr(GstElement) mic =
        gst_bin_get_by_name(GST_BIN(d->pipeline), "micencoder");
    g_autoptr(GstElement) cam =
        gst_bin_get_by_name(GST_BIN(d->pipeline), "cameraencoder");
    if (mic) {
      const auto rate = std::min(d->opusRate, d->stereo ? 48000u : 32000u);
      g_object_set(mic, "bitrate", int(limited ? rate : d->opusRate), nullptr);
    }
    if (cam) {
      if (d->h264)
        g_object_set(cam, "bitrate",
                     h264Bitrate(cam, limited ? 120000 : 700000), nullptr);
      else
        g_object_set(cam, "target-bitrate", limited ? 120000 : 700000, nullptr);
    }
    quality(d->requestedHeight);
    (*d->events)->notify("tcp-pressure", limited, "");
  }
  if (percent != d->percent && d->input[2]) {
    d->percent = percent;
    d->up.pacing.fps = percent <= 45   ? 15
                       : percent <= 65 ? 20
                       : percent <= 80 ? 24
                                       : 30;
    if (g_getenv("JITSI_NATIVE_VIDEO"))
      g_printerr("video: screen budget percent %d\n", percent);
    g_autoptr(GstElement) encoder =
        gst_bin_get_by_name(GST_BIN(d->pipeline), "screenencoder");
    d->applyScreenRate(encoder);
  }
  if (d->devices[2] && g_getenv("JITSI_NATIVE_VIDEO"))
    g_printerr("video: screen target kbps %d\n",
               d->screen.target(d->h264, d->percent) / 1000);
  if (d->red && redundant != d->redundant) {
    g_autoptr(GstIterator) encoders =
        gst_bin_iterate_all_by_element_factory_name(GST_BIN(d->rtc),
                                                    "rtpredenc");
    GValue item = G_VALUE_INIT;
    while (gst_iterator_next(encoders, &item) == GST_ITERATOR_OK) {
      auto *enc = g_value_get_object(&item);
      gint pt = -1;
      g_object_get(enc, "pt", &pt, nullptr);
      if (pt == int(d->red)) {
        g_object_set(enc, "distance", guint(redundant), nullptr);
        d->redundant = redundant;
      }
      g_value_unset(&item);
    }
  }
  return d->lastLoss >= 0;
}

void Media::stats() {
  struct Report {
    EventsPtr events;
    QJsonObject result;
  };
  QJsonObject snapshot{{"red", bool(d->red && d->redundant)}};
  if (d->devices[2]) {
    QMutexLocker guard(&d->up.lock);
    auto &up = d->up;
    const auto now = g_get_monotonic_time();
    const double seconds = std::max<gint64>(1, now - d->sampleTime) / 1e6;
    QJsonObject send{{"codec", d->codec},
                     {"height", up.height},
                     {"fps", qRound(up.frames / seconds)},
                     {"kbps", qRound(up.bytes * 0.008 / seconds)},
                     {"peakKB", qRound(up.peakBytes / 1000.0)},
                     {"uplink", d->uplink},
                     {"viewers", d->viewers},
                     {"target", d->screen.target(d->h264, d->percent) / 1000}};
    if (up.frames)
      send["encodeMs"] = qRound(up.encodeUs / (1000.0 * up.frames));
    if (d->lastLoss >= 0) {
      send["loss"] = d->lastLoss * 100.0 / 256;
      send["lossAge"] = up.screen.age;
    }
    if (up.height)
      snapshot["send"] = send;
    up.frames = up.bytes = up.peakBytes = up.encodeUs = 0;
    d->sampleTime = now;
  }
  auto report = [](GstPromise *promise, gpointer user) {
    if (gst_promise_wait(promise) != GST_PROMISE_RESULT_REPLIED)
      return;
    const auto *reply = gst_promise_get_reply(promise);
    if (!reply)
      return;
    QJsonArray rows;
    auto *data = static_cast<Report *>(user);
    auto &result = data->result;
    for (int i = 0; i < gst_structure_n_fields(reply); ++i) {
      auto *value = gst_structure_get_value(
          reply, gst_structure_nth_field_name(reply, i));
      if (!GST_VALUE_HOLDS_STRUCTURE(value))
        continue;
      auto *s = gst_value_get_structure(value);
      double rtt = 0, jitter = 0;
      if (gst_structure_get_double(s, "round-trip-time", &rtt) && rtt > 0)
        result["rtt"] = qRound(rtt * 1000);
      guint ssrc;
      guint64 bytes, packets;
      gint64 lost;
      if (!gst_structure_get_uint(s, "ssrc", &ssrc) ||
          !gst_structure_get_uint64(s, "bytes-received", &bytes) ||
          !gst_structure_get_uint64(s, "packets-received", &packets))
        continue;
      QJsonObject row{{"ssrc", qint64(ssrc)},
                      {"bytes", qint64(bytes)},
                      {"packets", qint64(packets)}};
      if (gst_structure_get_int64(s, "packets-lost", &lost) && lost >= 0)
        row["lost"] = qint64(lost);
      if (gst_structure_get_double(s, "jitter", &jitter))
        row["jitter"] = qRound(jitter * 1000);
      rows.append(row);
    }
    result["streams"] = rows;
    (*data->events)
        ->notify(
            "stats", 0,
            QJsonDocument(result).toJson(QJsonDocument::Compact).constData());
  };
  g_autoptr(GstPromise) promise = gst_promise_new_with_change_func(
      report, new Report{d->events, snapshot},
      [](gpointer p) { delete static_cast<Report *>(p); });
  g_signal_emit_by_name(d->rtc, "get-stats", nullptr, promise);
}

static void testReceivedFrame() {
  QImage image;
  {
    g_autoptr(GstCaps) caps =
        gst_caps_from_string("video/x-raw,format=BGRx,width=2,height=2");
    g_autoptr(GstBuffer) buffer = gst_buffer_new_allocate(nullptr, 32, nullptr);
    gsize offset[GST_VIDEO_MAX_PLANES]{};
    gint stride[GST_VIDEO_MAX_PLANES]{16};
    gst_buffer_add_video_meta_full(buffer, GST_VIDEO_FRAME_FLAG_NONE,
                                   GST_VIDEO_FORMAT_BGRx, 2, 2, 1, offset,
                                   stride);
    gst_buffer_memset(buffer, 0, 0, 32);
    gst_buffer_memset(buffer, 16, 255, 8);
    g_autoptr(GstSample) sample =
        gst_sample_new(buffer, caps, nullptr, nullptr);
    image = receivedFrame(sample);
    if (image.bytesPerLine() != 16)
      throw std::runtime_error("Video frame stride lost");
  }
  if (image.pixel(0, 0) != qRgb(0, 0, 0) ||
      image.pixel(0, 1) != qRgb(255, 255, 255))
    throw std::runtime_error("Video frame expired with its sample");
}

static void testScreenRepeats() {
  ScreenPacing pacing;
  Motion motion{pacing};
  pacing.packetRate = 3000000;
  if (motion.backlogged(-1, 1000000) || motion.backlogged(37500, 1010000) ||
      !motion.backlogged(143633, 1020000) || pacing.blockedUs ||
      !motion.backlogged(104346, 1120000) || pacing.blockedUs != 100000 ||
      motion.backlogged(0, 1150000) || pacing.deferred != 2)
    throw std::runtime_error("Incorrect capture gating on a busy TCP relay");
  g_autoptr(GstPad) pad = gst_pad_new("test", GST_PAD_SRC);
  g_autoptr(GstCaps) grid = gst_caps_from_string(
      "video/x-raw,format=I420,width=64,height=36,framerate=60/1");
  gst_pad_set_active(pad, TRUE);
  gst_pad_set_caps(pad, grid);
  g_autoptr(GstBuffer) page = gst_buffer_new_allocate(nullptr, 3456, nullptr);
  gst_buffer_memset(page, 0, 0, 3456);
  motion.fps(pad, page, 0);
  if (motion.fps(pad, page, GST_SECOND) != 8)
    throw std::runtime_error("Idle screen capture did not slow down");
  gst_buffer_memset(page, 0, 255, 4 * 64);
  if (motion.fps(pad, page, 2 * GST_SECOND) != 30)
    throw std::runtime_error("Scrolling a text pane stayed at 20 fps");
  gst_pad_set_active(pad, FALSE);

  g_autoptr(GstCaps) caps =
      gst_caps_from_string("video/x-raw,format=I420,width=8,height=4");
  g_autoptr(GstSample) previous = nullptr;
  GstClockTime deadline = 0;
  auto skip = [&](int tick, int changes, bool lossless = false) {
    g_autoptr(GstBuffer) buffer = gst_buffer_new_allocate(nullptr, 48, nullptr);
    gst_buffer_memset(buffer, 0, 0, 48);
    for (int i = 0; i < changes; ++i)
      gst_buffer_memset(buffer, 31 + 8 * i, 1, 1);
    GST_BUFFER_PTS(buffer) = tick * (GST_SECOND / 8);
    g_autoptr(GstSample) frame = gst_sample_new(buffer, caps, nullptr, nullptr);
    if (skipScreenRepeat(frame, previous, deadline, lossless))
      return true;
    gst_clear_sample(&previous);
    previous = gst_sample_ref(frame);
    return false;
  };
  for (int tick = 0; tick < 16; ++tick)
    if (skip(tick, 0))
      throw std::runtime_error("Screen startup frame skipped");
  int tick = 16;
  for (int changes : {1, 2, 3}) {
    if (skip(tick++, changes) || skip(tick++, changes))
      throw std::runtime_error("Small screen change lost on a temporal layer");
    if (!skip(tick++, changes) || skip(tick++, changes))
      throw std::runtime_error("Screen repeat cadence lost after a change");
  }
  gst_clear_sample(&previous);
  int sent = 0;
  for (int i = 0; i < 96; ++i) {
    const bool skipped = skip(i, 0, true);
    if (i >= 16 && !skipped)
      ++sent;
  }
  if (sent != 10)
    throw std::runtime_error("Excess lossless repeats: " +
                             std::to_string(sent));
  for (int i = 1; i <= 3; ++i)
    if (skip(94 + i * 2, i, true) || !skip(95 + i * 2, i, true))
      throw std::runtime_error("Lossless luma or chroma change lost");
  gst_clear_sample(&previous);
  if (skip(102, 3, true))
    throw std::runtime_error("Lossless refresh skipped");

  auto share = new_screen_share();
  auto changed = [&](GstClockTime pts, bool refresh = false) {
    g_autoptr(GstBuffer) buffer = gst_buffer_copy(page);
    GST_BUFFER_PTS(buffer) = pts;
    g_autoptr(GstSample) frame = gst_sample_new(buffer, grid, nullptr, nullptr);
    return screenFrame(*share, frame, refresh, deadline, false);
  };
  pause_screen(share, true);
  if (changed(0, true))
    throw std::runtime_error("Pause before the first frame leaked pixels");
  pause_screen(share, false);
  auto live = screenFrame(*share, previous, false, deadline, false);
  pause_screen(share, true);
  live.reset();
  auto frozen = changed(2 * GST_SECOND);
  if (!frozen || !gst_caps_is_equal(gst_sample_get_caps(frozen.get()), caps) ||
      gst_sample_get_buffer(frozen.get()) == gst_sample_get_buffer(previous) ||
      !sameScreen(frozen.get(), previous))
    throw std::runtime_error("Screen pause lost the original frame or format");
  if (changed(2 * GST_SECOND + GST_MSECOND) ||
      changed(2 * GST_SECOND + GST_MSECOND, true) != frozen ||
      changed(4 * GST_SECOND) != frozen || changed(0) != frozen)
    throw std::runtime_error("Screen pause failed on refresh or clock reset");
  pause_screen(share, false);
  auto resumed = changed(GST_MSECOND);
  if (!resumed || !gst_caps_is_equal(gst_sample_get_caps(resumed.get()), grid))
    throw std::runtime_error("Screen share did not resume with live pixels");
}

static void testReordering(Events &events, const char *codec,
                           bool unknownFirst = false, bool relay = false) {
  const bool vp9 = g_str_equal(codec, "VP9");
  VideoRecovery h264;
  if (h264.window(1, 1, 3) != 600 || h264.window(3, 3, 9) != 900)
    throw std::runtime_error("H.264 should extend only after a burst");
  VideoRecovery recovery{true};
  if (recovery.needsKeyframe(20, 1) || recovery.needsKeyframe(20, 1) ||
      recovery.needsKeyframe(40, 1) || recovery.needsKeyframe(50, 2) ||
      recovery.needsKeyframe(60, 2) || !recovery.needsKeyframe(70, 2) ||
      recovery.needsKeyframe(80, 2) || recovery.needsKeyframe(90, 2) ||
      recovery.needsKeyframe(100, 2) || !recovery.needsKeyframe(110, 2))
    throw std::runtime_error("Incorrect stalled video recovery cadence");
  recovery.needsKeyframe(111, 3);
  if (recovery.downloadLoss(1, 3) != -1 || recovery.downloadLoss(1, 8) != -1 ||
      recovery.downloadLoss(5, 40) != -1 ||
      recovery.downloadLoss(9, 100) != 8 ||
      recovery.downloadLoss(9, 180) != -1 || recovery.downloadLoss(9, 202) != 0)
    throw std::runtime_error("Incorrect screen download loss interval");
  if (recovery.window(1, 0, 12) != 600 || recovery.window(2, 0, 24) != 600 ||
      recovery.window(6, 0, 36) != 600 || recovery.window(10, 0, 48) != 320 ||
      recovery.window(10, 1, 48) != 900)
    throw std::runtime_error(
        "Video recovery window did not follow late packets");
  auto isolated = recovery;
  if (isolated.window(12, 3, 54) != 1500 || isolated.window(13, 4, 57) != 1500)
    throw std::runtime_error("One late packet cancelled burst recovery");
  for (int i = 0; i < 10; ++i)
    if (recovery.window(12, 3, 54) != 1500)
      throw std::runtime_error("Repeated late packets need a longer window");
  auto missing = recovery;
  if (missing.window(13, 3, 57) != 900 || missing.window(14, 3, 60) != 320)
    throw std::runtime_error("Unrecoverable gaps kept the longer window");
  for (int i = 0; i < 6; ++i)
    if (recovery.window(12, 3, 54) != 900)
      throw std::runtime_error("Video recovery window shrank too quickly");
  for (int i = 0; i < 10; ++i)
    if (recovery.window(13, 4, 57) != 900)
      throw std::runtime_error("Single late packet did not renew recovery");
  if (recovery.window(13, 4, 57) != 600)
    throw std::runtime_error("Video recovery window stayed enlarged");
  g_autoptr(GstElement) pipe = parse(
      "appsrc name=wire is-live=true do-timestamp=true format=time "
      "caps=application/x-rtp ! rtpbin name=rtp latency=120 rtp-profile=avpf "
      "rtp.send_rtcp_src_0 ! appsink name=feedback sync=false async=false "
      "rtp. ! appsink name=ordered sync=false async=false",
      false);
  g_autoptr(GstElement) rtp = gst_bin_get_by_name(GST_BIN(pipe), "rtp");
  g_autoptr(GstElement) wire = gst_bin_get_by_name(GST_BIN(pipe), "wire");
  g_autoptr(GstElement) sink = gst_bin_get_by_name(GST_BIN(pipe), "ordered");
  auto payload = [](GstElement *, guint, guint pt, gpointer data) -> GstCaps * {
    if (pt == 111)
      return gst_caps_from_string("application/x-rtp,media=audio,payload=111,"
                                  "clock-rate=48000,encoding-name=OPUS");
    if (pt != 100)
      return nullptr;
    return gst_caps_new_simple(
        "application/x-rtp", "media", G_TYPE_STRING, "video", "payload",
        G_TYPE_INT, 100, "clock-rate", G_TYPE_INT, 90000, "encoding-name",
        G_TYPE_STRING, data ? "VP9" : "VP8", "rtcp-fb-nack", G_TYPE_BOOLEAN,
        TRUE, "rtcp-fb-nack-pli", G_TYPE_BOOLEAN, TRUE, nullptr);
  };
  g_signal_connect(rtp, "request-pt-map", G_CALLBACK(+payload),
                   GINT_TO_POINTER(vp9));
  watchJitter(rtp, relay);
  const bool single = vp9 && !relay;
  if (single) {
    g_autoptr(GObject) session = nullptr;
    g_signal_emit_by_name(rtp, "get-internal-session", 0u, &session);
    g_object_set(session, "probation", 0u, nullptr);
  }
  auto send = [&](guint16 seq, guint8 pt = 100) {
    auto *buf = gst_rtp_buffer_new_allocate(1, 0, 0);
    GstRTPBuffer packet = GST_RTP_BUFFER_INIT;
    gst_rtp_buffer_map(buf, GST_MAP_WRITE, &packet);
    gst_rtp_buffer_set_ssrc(&packet, 42);
    gst_rtp_buffer_set_payload_type(&packet, pt);
    gst_rtp_buffer_set_seq(&packet, seq);
    gst_rtp_buffer_set_timestamp(&packet, pt == 111 ? 960 * seq : 0);
    gst_rtp_buffer_unmap(&packet);
    gst_app_src_push_buffer(GST_APP_SRC(wire), buf);
  };
  start(pipe);
  if (g_str_equal(codec, "OPUS")) {
    auto drain = [&](int count) {
      for (int i = 0; i < count; ++i) {
        g_autoptr(GstSample) sample =
            gst_app_sink_try_pull_sample(GST_APP_SINK(sink), GST_SECOND);
        if (!sample)
          return false;
      }
      return true;
    };
    for (auto seq : {1, 2, 5})
      send(seq, 111);
    bool ok = drain(3);
    // Two late packets after the gap has already been declared lost
    for (auto seq : {3, 4, 6})
      send(seq, 111);
    ok = ok && drain(1);
    g_autoptr(GstIterator) it = gst_bin_iterate_all_by_element_factory_name(
        GST_BIN(rtp), "rtpjitterbuffer");
    GValue value = G_VALUE_INIT;
    ok = ok && gst_iterator_next(it, &value) == GST_ITERATOR_OK;
    if (ok) {
      auto latency = [&] {
        guint ms = 0;
        g_object_get(g_value_get_object(&value), "latency", &ms, nullptr);
        return ms;
      };
      ok = latency() == 120;
      for (int tick = 0; tick <= 8; ++tick) {
        adaptJitter(GST_BIN(rtp), events);
        ok = ok && latency() == (tick < 8 ? 200 : 120);
      }
      g_value_unset(&value);
    }
    gst_element_set_state(pipe, GST_STATE_NULL);
    if (!ok)
      throw std::runtime_error(
          "Opus repair window did not follow late packets");
    return;
  }
  if (unknownFirst)
    for (auto seq : {65534, 65535, 0})
      send(seq, 41);
  send(1);
  std::vector<guint16> received;
  if (single) {
    g_autoptr(GstSample) first =
        gst_app_sink_try_pull_sample(GST_APP_SINK(sink), 350 * GST_MSECOND);
    if (!first) {
      gst_element_set_state(pipe, GST_STATE_NULL);
      throw std::runtime_error("First packet waited for the repair window");
    }
    received.push_back(1);
  }
  send(2);
  send(4);
  g_usleep(relay ? 710000 : vp9 ? 1150000 : 400000);
  send(3);
  while (received.size() < 4) {
    g_autoptr(GstSample) sample =
        gst_app_sink_try_pull_sample(GST_APP_SINK(sink), 500 * GST_MSECOND);
    if (!sample)
      break;
    guint16 seq;
    gst_buffer_extract(gst_sample_get_buffer(sample), 2, &seq, sizeof seq);
    received.push_back(GUINT16_FROM_BE(seq));
  }
  bool pli = false;
  if (vp9) {
    g_autoptr(GstElement) feedback =
        gst_bin_get_by_name(GST_BIN(pipe), "feedback");
    for (guint16 seq : {5, 6, 7}) {
      send(seq);
      g_autoptr(GstSample) sample =
          gst_app_sink_try_pull_sample(GST_APP_SINK(sink), 100 * GST_MSECOND);
      adaptJitter(GST_BIN(rtp), events);
    }
    const auto deadline = g_get_monotonic_time() + G_USEC_PER_SEC;
    while (!pli && g_get_monotonic_time() < deadline) {
      g_autoptr(GstSample) reply = gst_app_sink_try_pull_sample(
          GST_APP_SINK(feedback), 100 * GST_MSECOND);
      GstRTCPBuffer rtcp = GST_RTCP_BUFFER_INIT;
      if (!reply || !gst_rtcp_buffer_map(gst_sample_get_buffer(reply),
                                         GST_MAP_READ, &rtcp))
        continue;
      GstRTCPPacket packet;
      if (gst_rtcp_buffer_get_first_packet(&rtcp, &packet)) {
        do {
          pli =
              gst_rtcp_packet_get_type(&packet) == GST_RTCP_TYPE_PSFB &&
              gst_rtcp_packet_fb_get_type(&packet) == GST_RTCP_PSFB_TYPE_PLI &&
              gst_rtcp_packet_fb_get_media_ssrc(&packet) == 42;
        } while (!pli && gst_rtcp_packet_move_to_next(&packet));
      }
      gst_rtcp_buffer_unmap(&rtcp);
    }
  }
  gst_element_set_state(pipe, GST_STATE_NULL);
  if (received != std::vector<guint16>{1, 2, 3, 4})
    throw std::runtime_error("Late keyframe fragment discarded, received " +
                             std::to_string(received.size()) + " of 4");
  if (vp9 && !pli)
    throw std::runtime_error("No RTCP keyframe request for stalled VP9 stream");
}

static void testVideoLoss(const std::string &avcEncoder) {
  Uplink up;
  const bool h264 = !avcEncoder.empty();
  const auto encode = h264 ? avcEncoder + avcPay
                           : "vp8enc name=screenencoder deadline=1 "
                             "keyframe-max-dist=120 ! rtpvp8pay";
  g_autoptr(GstElement) pipe = parse(
      std::string(
          "videotestsrc pattern=smpte num-buffers=18 ! "
          "video/x-raw,format=I420,width=640,height=360,framerate=4/1 ! ") +
          encode + " timestamp-offset=0 mtu=1200 ! identity name=wire ! " +
          (h264 ? avcDecoder() : vp8),
      false);
  g_autoptr(GstElement) encoder =
      gst_bin_get_by_name(GST_BIN(pipe), "screenencoder");
  g_autoptr(GstElement) wire = gst_bin_get_by_name(GST_BIN(pipe), "wire");
  monitorEncoder(encoder, &up, wire);
  g_autoptr(GstPad) pad = gst_element_get_static_pad(wire, "src");
  struct Observation {
    gint64 first = 0, last = 0;
    guint packets = 0;
    bool requested = false;
  } burst;
  // The keyframe request cannot repair the frame already in flight
  gst_pad_add_probe(
      pad,
      GstPadProbeType(GST_PAD_PROBE_TYPE_BUFFER |
                      GST_PAD_PROBE_TYPE_EVENT_UPSTREAM),
      [](GstPad *, GstPadProbeInfo *info, gpointer data) {
        auto &burst = *static_cast<Observation *>(data);
        if (GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_EVENT_UPSTREAM) {
          if (!gst_video_event_is_force_key_unit(
                  GST_PAD_PROBE_INFO_EVENT(info)))
            return GST_PAD_PROBE_OK;
          burst.requested = true;
          return GST_PAD_PROBE_DROP;
        }
        guint32 stamp;
        auto *packet = GST_PAD_PROBE_INFO_BUFFER(info);
        if (gst_buffer_extract(packet, 4, &stamp, sizeof stamp) != sizeof stamp)
          return GST_PAD_PROBE_OK;
        if (!stamp) {
          burst.last = g_get_monotonic_time();
          if (!burst.packets++)
            burst.first = burst.last;
        }
        if (GUINT32_FROM_BE(stamp) == 45000) {
          burst.requested = false;
          return GST_PAD_PROBE_DROP;
        }
        return GST_PAD_PROBE_OK;
      },
      &burst, nullptr);
  g_autoptr(GstElement) sink = gst_bin_get_by_name(GST_BIN(pipe), "picture");
  gst_app_sink_set_max_buffers(GST_APP_SINK(sink), 0);
  start(pipe);
  std::vector<GstClockTime> stamps;
  while (auto *frame =
             gst_app_sink_try_pull_sample(GST_APP_SINK(sink), GST_SECOND)) {
    auto pts = GST_BUFFER_PTS(gst_sample_get_buffer(frame));
    stamps.push_back(gst_segment_to_running_time(gst_sample_get_segment(frame),
                                                 GST_FORMAT_TIME, pts) /
                     GST_MSECOND);
    gst_sample_unref(frame);
  }
  gst_element_set_state(pipe, GST_STATE_NULL);
  if (burst.packets < 4 || burst.last - burst.first < 2000)
    throw std::runtime_error(
        "Screen keyframe burst: " + std::to_string(burst.packets) +
        " packets in " + std::to_string(burst.last - burst.first) + " us");
  if (!burst.requested)
    throw std::runtime_error("No keyframe request after video loss");
  if (stamps != std::vector<GstClockTime>{0, 250, 4000, 4250})
    throw std::runtime_error(
        "Expected only intact frames after video loss, got " +
        std::to_string(stamps.size()) + " of 4");
}

void test_video_recovery(Events &events) {
  ScreenPacing pacing;
  pacing.packetRate = 675000;
  pacing.fps = 15;
  pacing.encoded(1000000, 8000);
  if (pacing.span < 60000 || pacing.span > 67000)
    throw std::runtime_error("Screen packets sent in a burst at 15 fps: " +
                             std::to_string(pacing.span) + " us");
  pacing.encoded(1100000, 36000);
  if (pacing.span < 100000 || pacing.span > 134000)
    throw std::runtime_error("Unbounded screen keyframe rate or delay");
  for (bool signedSequence : {false, true}) {
    Reports feedback;
    for (guint cycle : {0u, 1u, 2u}) {
      auto seq = [=](guint low) {
        return (cycle << 16) + low -
               (signedSequence && low >= 0x8000 ? 0x10000u : 0u);
      };
      for (guint n : {0u, 25u, 32767u, 32768u, 32800u, 65535u}) {
        feedback.receive(seq(n), 8);
        if (feedback.tick() != 8)
          throw std::runtime_error("Missing RTCP at RTP sequence " +
                                   std::to_string(n));
        if (n == 32768)
          feedback.receive(seq(32767), 90);
        if (n == 0 && cycle)
          feedback.receive(seq(65535) - 0x10000u, 90);
        feedback.receive(seq(n), 90);
        if (feedback.tick() != -1)
          throw std::runtime_error("Duplicate or reordered RTCP accepted");
      }
    }
    for (int i = 0; i < 12; ++i)
      feedback.tick();
    feedback.receive(0x2ffffu - (signedSequence ? 0x10000u : 0u), 90);
    if (feedback.tick() != -1)
      throw std::runtime_error("Expired RTCP became fresh without new packets");
    feedback.receive(0x3c000u, 4);
    if (feedback.tick() != 4)
      throw std::runtime_error("No RTCP recovery after a long gap");
  }
  VideoRecovery sparse;
  for (int tick = 1; tick <= 6; ++tick) {
    if (sparse.downloadLoss(tick / 2, tick * 3) != (tick == 6 ? 14 : -1))
      throw std::runtime_error("Missed loss on a sparse screen stream");
  }
  for (int tick = 1; tick <= 6; ++tick)
    if (sparse.downloadLoss(4, 18 + tick) != -1)
      throw std::runtime_error("Reported an isolated loss on an idle screen");
  if (sparse.downloadLoss(4, 34) != -1 || sparse.downloadLoss(4, 44) != 0)
    throw std::runtime_error("Stale loss carried into an active stream");
  if (vp9Decoder() != vp9 &&
      !checkDesktop(vp9Screen, vp9Decoder(),
                    "video/x-raw,format=I420,width=600,height=1035"))
    throw std::runtime_error("Odd-sized VP9 frames changed on fallback");
  VideoRecovery startup{true};
  if (startup.window(1, 0, 3) != VideoRecovery::maxRepairMs ||
      startup.window(2, 0, 6) != VideoRecovery::maxRepairMs ||
      startup.needsKeyframe(5, 1) || startup.window(2, 0, 6) != 600)
    throw std::runtime_error("Incorrect first frame recovery window");
  startup.window(3, 1, 9);
  startup.needsKeyframe(10, 1);
  startup.window(4, 1, 12);
  if (!startup.needsKeyframe(15, 1) || startup.window(5, 1, 15) != 1500 ||
      startup.needsKeyframe(20, 2) || startup.window(5, 1, 15) != 900)
    throw std::runtime_error("Late packets during a freeze need more time");
  testReordering(events, "OPUS");
  testReordering(events, "VP8");
  testReordering(events, "VP8", true);
  testReordering(events, "VP8", false, true);
  testReordering(events, "VP9");
  testReordering(events, "VP9", true, true);
}

void Media::test_feedback() {
  testReceivedFrame();
  testScreenRepeats();
  testVideoLoss(d->avcEncoder);
  g_autoptr(GstElement) rtp = gst_bin_get_by_name(GST_BIN(d->rtc), "rtpbin");
  for (guint ssrc : {42u, 43u}) {
    GstElement *fec = nullptr;
    g_signal_emit_by_name(rtp, "request-fec-decoder-full", 0u, ssrc,
                          guint(d->opusPt), &fec);
    if (!fec || !gst_bin_add(GST_BIN(rtp), fec))
      throw std::runtime_error("Missing WebRTC FEC decoder");
    gboolean passthrough = FALSE;
    g_object_get(fec, "passthrough", &passthrough, nullptr);
    if (!passthrough)
      throw std::runtime_error("Opus loss events suppressed on stream " +
                               std::to_string(ssrc));
  }
  g_autoptr(GstWebRTCICETransport) transport = bundleTransport(d->rtc);
  if (!transport)
    throw std::runtime_error("Missing bundled ICE transport");
  if (g_object_class_find_property(G_OBJECT_GET_CLASS(transport),
                                   "receive-buffer-size")) {
    gint size = 0;
    g_object_get(transport, "receive-buffer-size", &size, nullptr);
    if (size < 1024 * 1024)
      throw std::runtime_error("Missing ICE receive buffer request");
  }
  auto report = [&](guint seq, guint8 loss, int audioLoss = -1) {
    g_autoptr(GstBuffer) buffer = gst_rtcp_buffer_new(1200);
    GstRTCPBuffer rtcp = GST_RTCP_BUFFER_INIT;
    gst_rtcp_buffer_map(buffer, GST_MAP_READWRITE, &rtcp);
    GstRTCPPacket rr;
    gst_rtcp_buffer_add_packet(&rtcp, GST_RTCP_TYPE_RR, &rr);
    gst_rtcp_packet_add_rb(&rr, d->up.screen.ssrc, loss, 0, seq, 0, 0, 0);
    gst_rtcp_packet_add_rb(&rr, d->up.audio.ssrc,
                           audioLoss < 0 ? loss : audioLoss, 0, seq, 0, 0, 0);
    gst_rtcp_buffer_unmap(&rtcp);
    d->up.receive(buffer);
    adapt(100);
  };
  g_autoptr(GstElement) encoder =
      gst_bin_get_by_name(GST_BIN(d->pipeline), "screenencoder");
  guint rate = 0;
  const bool kbps =
      d->h264 && d->avcEncoder.find("openh264enc") == std::string::npos;
  if (d->h264) {
    g_object_get(encoder, "bitrate", &rate, nullptr);
    if (rate != (kbps ? 4400u : 4400000u))
      throw std::runtime_error("Missing full-rate H.264 screen profile");
    if (d->avcEncoder.find("nvh264enc") != std::string::npos &&
        g_object_class_find_property(G_OBJECT_GET_CLASS(encoder),
                                     "vbv-buffer-size")) {
      guint vbv = 0;
      g_object_get(encoder, "vbv-buffer-size", &vbv, nullptr);
      if (!vbv || vbv > rate / 5)
        throw std::runtime_error("Unbounded NVENC screen burst");
    }
  }
  for (guint i = 97; i < 100; ++i)
    report(i, 0);
  report(100, 133, 218);
  if (d->percent != 80)
    throw std::runtime_error(
        "Missed 52% screen and 85% audio loss after clean reports");
  for (int i = 0; i < 4; i++)
    report(100, 16);
  g_object_get(encoder, d->h264 ? "bitrate" : "target-bitrate", &rate, nullptr);
  if (d->percent != 80 ||
      rate != guint(d->screen.bitrate * 80 / (kbps ? 100000 : 100)))
    throw std::runtime_error(
        "RTCP loss or duplicate feedback ignored incorrectly");
  for (guint i = 1; i <= 5; i++)
    report(100 + i, 0);
  if (d->percent != 90 || (d->red && d->redundant))
    throw std::runtime_error("Bitrate recovery or RED standby failed");
  report(106, 0, 32);
  if (d->percent != 72)
    throw std::runtime_error(
        "Screen ramp-up ignored audio loss on the same connection");
  if (!d->redundant)
    throw std::runtime_error("RED failed to resume");
  Motion blocked{d->up.pacing};
  blocked.backlogged(42540, 1000000);
  blocked.backlogged(101808, 4000000);
  report(107, 0);
  if (d->percent != 20)
    throw std::runtime_error(
        "Three seconds without a frame ignored during cooldown");
  for (guint i = 108; i < 125; ++i) {
    d->up.pacing.blockedUs = 100000;
    report(i, 0);
  }
  if (d->percent != 20)
    throw std::runtime_error("Clean RTCP hid a persistent TCP backlog");
  if (d->screen.height != 360 || d->up.pacing.packetRate != 120000)
    throw std::runtime_error("TCP backlog left the HD stream above 120 kbps");
  auto checkRates = [&](int audio, int camera) {
    g_autoptr(GstElement) mic =
        gst_bin_get_by_name(GST_BIN(d->pipeline), "micencoder");
    g_autoptr(GstElement) cam =
        gst_bin_get_by_name(GST_BIN(d->pipeline), "cameraencoder");
    int opus = 0, video = 0;
    if (mic)
      g_object_get(mic, "bitrate", &opus, nullptr);
    if (cam)
      g_object_get(cam, d->h264 ? "bitrate" : "target-bitrate", &video,
                   nullptr);
    if (opus != audio ||
        video != (d->h264 && !d->openCamera ? camera / 1000 : camera))
      throw std::runtime_error(
          "Wrong microphone or camera budget under TCP pressure");
  };
  checkRates(d->stereo ? 48000 : 32000, 120000);
  for (guint i = 125; i < 134; ++i)
    report(i, 0);
  checkRates(96000, 700000);
  if (d->percent != 40 || d->screen.height != 1080)
    throw std::runtime_error("Screen failed to recover after TCP drained");
  report(134, 2);
  if (!d->redundant || d->percent != 40)
    throw std::runtime_error("Small losses should only reactivate RED");
  adapt(35);
  g_object_get(encoder, d->h264 ? "bitrate" : "target-bitrate", &rate, nullptr);
  if (d->percent != 35 || d->up.pacing.fps != 15 ||
      rate != guint(d->screen.bitrate * 35 / (kbps ? 100000 : 100)))
    throw std::runtime_error("Viewer download loss ignored");
  adapt(20);
  g_object_get(encoder, d->h264 ? "bitrate" : "target-bitrate", &rate, nullptr);
  if (d->percent != 20 || d->up.pacing.fps != 15 || d->screen.height != 1080 ||
      rate != guint(d->screen.bitrate * 20 / (kbps ? 100000 : 100)))
    throw std::runtime_error("Persistent viewer loss ignored");
  adapt(100);
  if (d->percent != 25)
    throw std::runtime_error("Viewer bandwidth recovered too quickly");
  for (guint i = 135; i < 175; ++i)
    report(i, 0);
  if (d->percent != 100)
    throw std::runtime_error("Screen failed to recover its full budget");
  for (guint i = 175; i < 191; ++i)
    report(i, i % 2 ? 42 : 0, 0);
  if (d->uplink != 20 || d->percent != 20)
    throw std::runtime_error("Persistent 16.4% screen loss left budget at " +
                             std::to_string(d->uplink) + "%");
  for (guint i = 191; i < 198; ++i)
    report(i, 0);
  if (d->uplink <= 20 || d->uplink > 40 || d->tcpLimited)
    throw std::runtime_error("Screen did not recover gradually after loss");
  ScreenPacing pacing;
  pacing.losslessRate = 800000;
  pacing.encoded(1000000, 10000);
  if (pacing.resume != 1100000)
    throw std::runtime_error("Wrong lossless frame cost");
  pacing.encoded(1100000, 200000);
  if (pacing.resume != 1600000)
    throw std::runtime_error("Lossless keyframe stalled capture");
}

void Media::test_red(bool network) {
  g_autoptr(GstIterator) encoders =
      gst_bin_iterate_all_by_element_factory_name(GST_BIN(d->rtc), "rtpredenc");
  GValue item = G_VALUE_INIT;
  bool configured = false;
  while (gst_iterator_next(encoders, &item) == GST_ITERATOR_OK) {
    gint pt = -1;
    guint distance = 0, sent = 0;
    g_object_get(g_value_get_object(&item), "pt", &pt, "distance", &distance,
                 "sent", &sent, nullptr);
    configured |= pt == int(d->red) && distance == guint(d->redundant) &&
                  (!network || sent > 0);
    g_value_unset(&item);
  }
  if (!configured)
    throw std::runtime_error("Opus RED encoder not configured");
}

void Media::test_sources(bool network, uint32_t audio_ssrc,
                         uint32_t desktop_ssrc, uint32_t screen_fps) {
  for (auto *name : {"sink_0", "sink_1"}) {
    g_autoptr(GstPad) pad = gst_element_get_static_pad(d->rtc, name);
    GstElement *loop = nullptr;
    bool video = g_str_equal(name, "sink_1");
    if (!network && video) {
      auto *branch = parse("appsrc name=loop is-live=true format=time ! " +
                               (d->h264 ? avcDecoder() : vp8),
                           true);
      loop = gst_bin_get_by_name(GST_BIN(branch), "loop");
      samples(branch, "picture", new Context{d->events, desktop_ssrc});
      gst_bin_add(GST_BIN(d->pipeline), branch);
      gst_element_sync_state_with_parent(branch);
    } else if (!network) {
      auto *audio = parse("appsrc name=loop is-live=true format=time ! " +
                              opus + "tee name=split ! queue ! " + testSink +
                              " split. ! queue ! " + playbackSink,
                          true);
      loop = gst_bin_get_by_name(GST_BIN(audio), "loop");
      filterOpusGaps(audio);
      g_autoptr(GstElement) depay =
          gst_bin_get_by_name(GST_BIN(audio), "depay");
      g_autoptr(GstPad) packets = gst_element_get_static_pad(depay, "src");
      gst_pad_add_probe(
          packets, GST_PAD_PROBE_TYPE_BUFFER,
          [](GstPad *pad, GstPadProbeInfo *info, gpointer data) {
            const auto count = ++*static_cast<unsigned *>(data);
            if (count != 6 && count != 10)
              return GST_PAD_PROBE_OK;
            auto pts = GST_BUFFER_PTS(GST_PAD_PROBE_INFO_BUFFER(info));
            const auto duration = count == 6 ? 3500 : 8400 * GST_MSECOND;
            gst_pad_push_event(pad, gst_event_new_gap(pts, duration));
            return count == 6 ? GST_PAD_PROBE_OK : GST_PAD_PROBE_REMOVE;
          },
          new unsigned(0),
          [](gpointer p) { delete static_cast<unsigned *>(p); });
      listenForTone(audio, d->events);
      playback(audio, d->events, audio_ssrc, d->mix, true);
      gst_bin_add(GST_BIN(d->pipeline), audio);
      gst_element_sync_state_with_parent(audio);
    }
    auto observe = [](GstPad *pad, GstPadProbeInfo *info, gpointer data) {
      auto *ctx = static_cast<Context *>(data);
      auto report = [&](GstBuffer *buffer) {
        guint32 header[2];
        if (gst_buffer_extract(buffer, 4, header, sizeof header) !=
            sizeof header)
          return;
        auto stamp = GUINT32_FROM_BE(header[0]);
        auto id = GUINT32_FROM_BE(header[1]);
        (*ctx->events)->notify("rtp", id, std::to_string(stamp));
        if (ctx->ssrc && gst_buffer_get_size(buffer) > 1200)
          ctx->send("error", id == ctx->ssrc ? "Oversized screen RTP packet"
                                             : "Oversized camera RTP packet");
        if (!ctx->ssrc)
          (*ctx->events)
              ->notify("opus-bytes", gst_buffer_get_size(buffer) - 12, "");
        if (ctx->source) {
          if (ctx->ssrc) {
            if (id != ctx->ssrc)
              return;
            // Test RTP has a fixed 12-byte header and a 15-bit VP8 PictureID
            guint8 desc[6];
            if (gst_buffer_extract(buffer, 12, desc, sizeof desc) ==
                    sizeof desc &&
                (desc[0] & 0x80) && (desc[1] & 0xe0) == 0xe0 &&
                (desc[2] & 0x80)) {
              const auto layer = desc[5] >> 6;
              if ((desc[0] & 0x1f) == 0x10) {
                const bool disposable = (desc[0] & 0x20) && (desc[5] & 0x20);
                (*ctx->events)
                    ->notify("screen-layer", layer,
                             disposable ? "disposable" : "");
              }
              if (layer)
                return;
            }
            // A late viewer misses the first keyframe
            if (!GST_CLOCK_TIME_IS_VALID(ctx->captureStart))
              ctx->captureStart = stamp;
            if (stamp == ctx->captureStart)
              return;
          }
          g_autoptr(GstCaps) caps = gst_pad_get_current_caps(pad);
          gst_app_src_set_caps(GST_APP_SRC(ctx->source), caps);
          auto *packet = gst_buffer_copy(buffer);
          if (ctx->ssrc) {
            // The bridge renumbers packets after filtering the upper layer
            guint16 seq = GUINT16_TO_BE(ctx->count);
            ++ctx->count;
            gst_buffer_fill(packet, 2, &seq, sizeof seq);
          } else {
            // Model small timing corrections from the receiver's jitter buffer
            guint8 seq = 0;
            gst_buffer_extract(packet, 3, &seq, 1);
            if (seq & 1)
              GST_BUFFER_PTS(packet) += 3 * GST_MSECOND;
          }
          gst_app_src_push_buffer(GST_APP_SRC(ctx->source), packet);
        }
      };
      if (GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_BUFFER) {
        report(GST_PAD_PROBE_INFO_BUFFER(info));
      } else {
        auto *list = GST_PAD_PROBE_INFO_BUFFER_LIST(info);
        for (guint i = 0; i < gst_buffer_list_length(list); i++)
          report(gst_buffer_list_get(list, i));
      }
      return ctx->id ? GST_PAD_PROBE_OK : GST_PAD_PROBE_DROP;
    };
    gst_pad_add_probe(
        pad,
        GstPadProbeType(GST_PAD_PROBE_TYPE_BUFFER |
                        GST_PAD_PROBE_TYPE_BUFFER_LIST),
        observe,
        new Context{d->events, network, loop, video ? desktop_ssrc : 0},
        [](gpointer data) { delete static_cast<Context *>(data); });
  }
  test_microphone();
  source(1, true, "videotestsrc is-live=true");
  // Start late, like a capture stream resuming after an idle period
  source(2, true,
         std::string("videotestsrc pattern=") +
             (screen_fps == 24 ? "black" : "ball") +
             " timestamp-offset=300000000 ! video/x-raw," +
             (screen_fps == 24 ? "format=BGRx," : "format=I420,") +
             (network && screen_fps == 24 && !d->h264
                  ? "width=600,height=1035"
                  : "width=1920,height=1080") +
             ",framerate=" + std::to_string(screen_fps) +
             "/1 ! clocksync name=window");

  // PipeWire supplies no pixel aspect ratio when it fixates the caps
  g_autoptr(GstElement) window =
      gst_bin_get_by_name(GST_BIN(d->devices[2]), "window");
  g_autoptr(GstPad) src = gst_element_get_static_pad(window, "src");
  g_autoptr(GstCaps) desktop = gst_caps_from_string(
      "video/x-raw,format=BGRx,width=1920,height=1080,framerate=0/1");
  g_autoptr(GstCaps) caps =
      gst_caps_fixate(gst_pad_peer_query_caps(src, desktop));
  GstVideoInfo info;
  if (!gst_video_info_from_caps(&info, caps) || info.par_n != info.par_d)
    throw std::runtime_error("Screen capture negotiated non-square pixels");
#ifndef Q_OS_MACOS
  if (canImportDmaBuf()) {
    g_autoptr(GstElement) bridge = parse(
        "identity name=source" + dmaImport +
            " ! video/x-raw,pixel-aspect-ratio=1/1 ! videoconvertscale ! " +
            d->screen.caps(true) + " ! fakesink",
        false);
    g_autoptr(GstElement) input =
        gst_bin_get_by_name(GST_BIN(bridge), "source");
    g_autoptr(GstPad) pad = gst_element_get_static_pad(input, "src");
    for (auto *format :
         {"video/x-raw,format=BGRx",
          "video/x-raw(memory:DMABuf),format=DMA_DRM,drm-format=XR24",
          "video/x-raw(memory:DMABuf),format=DMA_DRM,drm-format=AR24"}) {
      g_autoptr(GstCaps) offered = gst_caps_from_string(
          (std::string(format) + ",width=1920,height=1080,framerate=0/1")
              .c_str());
      g_autoptr(GstCaps) accepted = gst_pad_peer_query_caps(pad, offered);
      if (!accepted || gst_caps_is_empty(accepted))
        throw std::runtime_error(std::string("Rejected PipeWire format: ") +
                                 format);
    }
  }
#endif
}

void test_echo_alignment() {
  auto echo = std::make_unique<Echo>();
  g_autoptr(GRand) random = g_rand_new_with_seed(47);
  constexpr int frame = 960;
  constexpr auto bytes = frame * sizeof(gint16);
  std::vector<gint16> speaker(208 * frame);
  for (auto &sample : speaker)
    sample = g_rand_int_range(random, -8000, 8000);
  for (int i = 0; i < 207; ++i) {
    const auto *now = speaker.data() + i * frame;
    float mixed[frame];
    for (int j = 0; j < frame; ++j)
      mixed[j] = now[j] / 32768.f;
    g_autoptr(GstBuffer) output = gst_buffer_new_memdup(mixed, sizeof mixed);
    echo->record(output);
    if (i < 102)
      continue;
    // A one-frame clock correction must preserve WebRTC's fine alignment
    const int lag = i < 150 ? 101 : i < 200 ? 100 : 5;
    // Future samples cannot match the speaker history
    const auto *mic = i < 205 ? now - lag * frame - frame / 2 : now + frame;
    g_autoptr(GstBuffer) residual = gst_buffer_new_memdup(mic, bytes);
    GstPadProbeInfo info{};
    GST_PAD_PROBE_INFO_DATA(&info) = gst_buffer_ref(residual);
    const auto result = echo->reference(&info);
    g_autoptr(GstBuffer) ref = GST_PAD_PROBE_INFO_BUFFER(&info);
    if (result != GST_PAD_PROBE_OK ||
        ((i == 149 || i == 199) &&
         gst_buffer_memcmp(ref, 0, now - (lag - 4) * frame, bytes)))
      throw std::runtime_error("Echo reference drift at block " +
                               std::to_string(i));
    echo->suppress(residual);
    if (i >= 200 && i < 205) {
      gint16 block[frame];
      if (gst_buffer_extract(residual, 0, block, bytes) != bytes ||
          std::any_of(std::begin(block), std::end(block),
                      [](int v) { return std::abs(v) > 800; }))
        throw std::runtime_error("Echo leaked on delay change at block " +
                                 std::to_string(i));
    }
    if (i == 206 &&
        gst_buffer_memcmp(residual, bytes / 2, mic + frame / 2, bytes / 2))
      throw std::runtime_error("Local speech suppressed after delay change");
  }
}

void Media::test_echo(bool stereo, bool burst) {
  g_autoptr(GstPlugin) plugin =
      gst_registry_find_plugin(gst_registry_get(), "webrtcdsp");
  g_autofree char *version = gst_version_string();
  g_print("AEC %s webrtcdsp=%s channels=%d capture=%d ms\n", version,
          plugin ? gst_plugin_get_version(plugin) : "missing", stereo ? 2 : 1,
          burst ? 60 : 10);
  d->stereo = stereo;
  auto *sent = parse("appsrc name=sent is-live=true format=time caps=\"" +
                         std::string(raw(false, stereo)) +
                         "\" ! appsink name=result sync=false async=false",
                     true);
  gst_bin_add(GST_BIN(d->pipeline), sent);
  d->input[0] = gst_bin_get_by_name(GST_BIN(sent), "sent");
  g_autoptr(GstElement) result = gst_bin_get_by_name(GST_BIN(sent), "result");
  auto join = [&](guint ssrc) {
    auto *remote = parse("audiotestsrc is-live=true samplesperbuffer=480 "
                         "wave=pink-noise volume=0.8 ! " +
                             playbackSink,
                         true);
    gst_bin_add(GST_BIN(d->pipeline), remote);
    playback(remote, d->events, ssrc, d->mix);
    if (!gst_element_sync_state_with_parent(remote))
      throw std::runtime_error("Could not start simulated participant");
  };
  d->mix.prepare(d->events, true);
  g_autoptr(GstElement) monitor =
      gst_bin_get_by_name(GST_BIN(d->mix.output), "monitor");
  start(d->pipeline);
  if (!stereo) {
    join(123);
    g_usleep(450000);
  }
  // Capture drivers can deliver several microphone frames at once
  filters(true, false);
  if (!d->mix.echo)
    throw std::runtime_error("Echo cancellation unavailable");
  d->mix.echo->trace = true;
  std::string capture =
      "appsrc name=mic is-live=true do-timestamp=true format=time "
      "caps=audio/x-raw,format=F32LE,rate=48000,channels=2,layout=interleaved";
  if (burst)
    capture += " ! audiobuffersplit output-buffer-duration=6/100";
  source(0, true, capture);
  auto *mic = gst_bin_get_by_name(GST_BIN(d->devices[0]), "mic");
  struct Room {
    GstElement *mic;
    bool stereo, burst;
    unsigned lag(unsigned frame) const {
      // Some devices change their latency while the speakers are idle
      return (frame < 300 || (burst && frame >= 840)) == stereo ? 48217 : 2619;
    }
    float delay[50000]{};
    std::atomic<double> power[1160]{};
    unsigned count = 0;
    ~Room() { gst_object_unref(mic); }
  };
  auto echo = [](GstElement *, GstBuffer *buf, GstPad *, Room *ctx) {
    float block[960];
    if (gst_buffer_extract(buf, 0, block, sizeof block) != sizeof block)
      return;
    const unsigned lag = ctx->lag(ctx->count);
    double energy = 0;
    double level = 0;
    if (ctx->count >= 600 && ctx->count < 680)
      level = 0.25;
    if (ctx->count >= 850 && ctx->count < 880)
      level = 0.065;
    if (ctx->count >= 1110)
      level = 0.125;
    for (unsigned i = 0; i < 480; ++i) {
      float local = level * std::sin(i * 2 * G_PI / 60);
      const auto pos = ctx->count * 480 + i;
      ctx->delay[pos % 50000] = 0.25f * (block[2 * i] + block[2 * i + 1]);
      const auto heard = pos + 50000 - lag;
      const float echo =
          ctx->delay[heard % 50000] + 0.3f * ctx->delay[(heard - 713) % 50000];
      energy += echo * echo;
      block[2 * i] = block[2 * i + 1] = local + echo;
    }
    if (ctx->count < std::size(ctx->power))
      ctx->power[ctx->count] = energy / 480;
    ++ctx->count;
    auto *copy = gst_buffer_new_memdup(block, sizeof block);
    GST_BUFFER_DURATION(copy) = GST_BUFFER_DURATION(buf);
    gst_app_src_push_buffer(GST_APP_SRC(ctx->mic), copy);
  };
  auto *room = new Room{mic, stereo, burst};
  g_signal_connect_data(
      monitor, "handoff", G_CALLBACK(+echo), room,
      [](gpointer p, GClosure *) { delete static_cast<Room *>(p); },
      GConnectFlags(0));
  if (stereo)
    join(123);
  volume(456, 50);
  join(456);
  auto *second = d->mix.inputs.value(456).source;
  if (d->mix.attach(456) != second || d->mix.inputs.size() != 2)
    throw std::runtime_error("Duplicate playback input");
  gint64 energy = 0;
  double dryEnergy = 0, onsetDry = 0, onsetWet = 0;
  double tone = 0;
  int onset = -1;
  bool leaked = false;
  for (int i = 0; i < 1160; ++i) {
    if (i == 680)
      volume(456, 0);
    if (i == 900)
      volume(456, 100);
    if (i == 300) {
      g_print("AEC restarting output at block=%d, delay=%.1f->%.1f ms\n", i,
              room->lag(i - 1) / 48.0, room->lag(i) / 48.0);
      volume(123, 0);
      volume(456, 100);
      g_autoptr(GstPad) pad = gst_element_get_static_pad(second, "src");
      gst_pad_add_probe(
          pad, GST_PAD_PROBE_TYPE_BUFFER,
          [](GstPad *, GstPadProbeInfo *info, gpointer data) {
            const auto *buffer = GST_PAD_PROBE_INFO_BUFFER(info);
            if (!GST_BUFFER_FLAG_IS_SET(buffer, GST_BUFFER_FLAG_DISCONT))
              return GST_PAD_PROBE_OK;
            const auto now =
                gst_element_get_current_running_time(GST_ELEMENT(data));
            g_print("AEC first playback after restart pts=%.1f ms running=%.1f "
                    "ms\n",
                    GST_BUFFER_PTS(buffer) / 1e6, now / 1e6);
            return GST_PAD_PROBE_REMOVE;
          },
          second, nullptr);
      const auto started = g_get_monotonic_time();
      update_audio({false, true});
      g_print("AEC update_audio took %.1f ms\n",
              (g_get_monotonic_time() - started) / 1000.0);
    }
    g_autoptr(GstSample) sample =
        gst_app_sink_try_pull_sample(GST_APP_SINK(result), GST_SECOND);
    if (!sample)
      throw std::runtime_error("No microphone signal at block " +
                               std::to_string(i));
    gint16 block[960];
    const unsigned n = stereo ? 960 : 480;
    auto *buffer = gst_sample_get_buffer(sample);
    const auto size = gst_buffer_get_size(buffer);
    if (size != n * 2 || gst_buffer_extract(buffer, 0, block, size) != size)
      throw std::runtime_error("Invalid microphone block " + std::to_string(i) +
                               ", bytes=" + std::to_string(size) +
                               " expected=" + std::to_string(n * 2));
    gint64 wet = 0;
    for (unsigned j = 0; j < n; ++j)
      wet += block[j] * block[j];
    constexpr double scale = 0.8 * 32768;
    const double dryBlock = room->power[i].load() * scale * scale;
    if (i == 300 || i == 900) {
      if (onset < 0)
        throw std::runtime_error("Missing remote audio before pause");
      onset = -1;
      onsetDry = onsetWet = 0;
    }
    if (onset < 0 && dryBlock > 300 * 300)
      onset = i;
    if (onset >= 0 && i < onset + 50) {
      onsetDry += dryBlock;
      onsetWet += double(wet) / n;
      const auto blocks = i - onset + 1;
      if (blocks == 1 || blocks == 10 || blocks == 50) {
        g_print("AEC onset block=%d delay=%.1f ms duration=%d ms echo=%.1f "
                "output=%.1f RMS "
                "attenuation=%.2f dB\n",
                onset, room->lag(i) / 48.0, blocks * 10,
                std::sqrt(onsetDry / blocks), std::sqrt(onsetWet / blocks),
                onsetWet ? 10 * std::log10(onsetDry / onsetWet) : INFINITY);
        if (blocks >= 10)
          leaked |= onsetWet * 100 > onsetDry;
      }
    }
    if (i % 100 == 0) {
      energy = 0;
      dryEnergy = 0;
    }
    energy += wet;
    dryEnergy += dryBlock;
    // Measure the local tone separately so a loud echo cannot pass this check
    if ((i >= 850 && i < 880) || i >= 1110) {
      double x = 0, y = 0;
      for (int j = 0; j < 480; ++j) {
        const auto phase = j * 2 * G_PI / 60;
        const auto v = block[j * (stereo ? 2 : 1)];
        x += v * std::cos(phase);
        y += v * std::sin(phase);
      }
      tone += std::hypot(x, y) * std::sqrt(2.) / 480;
      if (i == 879 || i == 1159) {
        const auto rms = tone / (i == 879 ? 30 : 50);
        const int minimum = i == 879 ? 500 : 1000;
        g_print("AEC local speech block=%d output=%.1f RMS minimum=%d RMS\n", i,
                rms, minimum);
        if (rms < minimum)
          throw std::runtime_error("Local speech lost around pause");
        tone = 0;
      }
    }
    if (i >= 680)
      continue;
    if (i % 100 == 99 || i == 679) {
      const double rms = std::sqrt(double(energy) / ((i % 100 + 1) * n));
      const double dry = std::sqrt(dryEnergy / (i % 100 + 1));
      if (i != 299 && i != 599 && i != 679) {
        g_print(
            "AEC adapting block=%d delay=%.1f ms echo=%.1f output=%.1f RMS\n",
            i, room->lag(i) / 48.0, dry, rms);
        continue;
      }
      if (dry < 600)
        throw std::runtime_error(
            "Missing remote audio at block " + std::to_string(i) +
            ", echo=" + std::to_string(dry) + " RMS minimum=600 RMS");
      if (i == 679) {
        g_print("AEC local-tone block=%d echo=%.1f output=%.1f RMS "
                "minimum=2000 RMS\n",
                i, dry, rms);
        if (rms < 2000)
          throw std::runtime_error("Local signal lost");
        continue;
      }
      constexpr double ratio = 4;
      g_print("AEC %s block=%d delay=%.1f ms echo=%.1f output=%.1f RMS "
              "limit=%.1f RMS attenuation=%.2f dB required=%.2f dB\n",
              i == 299 ? "initial" : "after-restart", i, room->lag(i) / 48.0,
              dry, rms, dry / ratio,
              rms ? 20 * std::log10(dry / rms) : INFINITY,
              20 * std::log10(ratio));
      if (rms > dry / ratio)
        throw std::runtime_error("Echo still audible");
    }
  }
  if (onset < 900 || onset >= 1060)
    throw std::runtime_error("Missing echo after pause");
  if (leaked)
    throw std::runtime_error("Echo leaked at speech onset");
}

void Media::test_microphone() {
  // Deliver 10 ms chunks in bursts, as after a capture thread stall
  source(
      0, true,
      "audiotestsrc is-live=true samplesperbuffer=2880 wave=sine "
      "freq=440 volume=0.99 ! audio/x-raw,format=S32LE,"
      "rate=48000,channels=2 ! audiobuffersplit output-buffer-duration=1/100");
}

#ifdef Q_OS_MACOS
void Media::screen(int32_t, uint32_t, uint64_t,
                   std::shared_ptr<ScreenShare> share) {
  source(2, bool(share),
         "avfvideosrc capture-screen=true capture-screen-cursor=true", share);
}
#else
void Media::screen(int32_t fd, uint32_t node, uint64_t serial,
                   std::shared_ptr<ScreenShare> share) {
  std::string device = "pipewiresrc do-timestamp=true keepalive-time=150 fd=" +
                       std::to_string(fd);
  device += serial ? " target-object=" + std::to_string(serial)
                   : " path=" + std::to_string(node);
  if (share &&
      (g_getenv("NIRI_SOCKET") ||
       g_strcmp0(g_getenv("XDG_CURRENT_DESKTOP"), "niri") == 0) &&
      canImportDmaBuf()) {
    device += dmaImport;
    if (g_getenv("JITSI_NATIVE_VIDEO"))
      g_printerr("video: screen import glupload\n");
  }
  source(2, bool(share), device, share);
}
#endif

void Media::source(unsigned channel, bool enabled, const std::string &device,
                   std::shared_ptr<ScreenShare> share) {
  auto *&dev = d->devices[channel];
  bool video = channel != 0;
  auto key = channel == 2 ? G_MAXUINT : 0u;
  if (!enabled) {
    stop(dev);
    if (video) {
      QMutexLocker lock(&framesLock);
      previews.remove(key);
    }
    return;
  }
  if (dev)
    return;
  if (!d->input[channel])
    throw std::runtime_error("Сервер не поддерживает этот поток");
  if (!video)
    d->micSource = device;
  std::string pipeline = device;
  if (channel == 2) {
    // Otherwise PipeWire picks the scaler's minimum pixel ratio of 1/INT_MAX
    pipeline += " ! video/x-raw,pixel-aspect-ratio=1/1 ! "
                "videoconvertscale name=screenconvert n-threads=3 ! ";
  } else if (video) {
    pipeline += " ! videoconvert ! videoscale ! videorate ! ";
  } else {
    // Leave about 2 dB of headroom for peaks introduced by Opus
    pipeline += " ! audioconvert ! audioresample quality=10 ! "
                "audio/x-raw,format=F32LE,channels=" +
                std::to_string(d->stereo ? 2 : 1) +
                ",rate=48000 ! "
                "volume volume=0.8 ! audioconvert ! ";
  }
  if (channel == 2)
    pipeline += std::string("capsfilter name=screenformat caps=\"") +
                d->screen.caps(true) + "\"";
  else
    pipeline += raw(video, d->stereo);
  const auto probe = std::string("echo-") + GST_OBJECT_NAME(d->pipeline);
  if (!video && (d->mix.echo || d->noiseSuppression)) {
    if (d->mix.echo)
      pipeline += " ! audiobuffersplit output-buffer-duration=1/100 "
                  "strict-buffer-size=true "
                  "! tee name=blocks blocks. ! webrtcechoprobe name=" +
                  probe +
                  " ! fakesink sync=false async=false blocks. ! webrtcdsp "
                  "echo-cancel=true probe=" +
                  probe;
    else
      pipeline += " ! webrtcdsp echo-cancel=false";
    pipeline += " gain-control=false";
    pipeline += d->noiseSuppression
                    ? " noise-suppression=true noise-suppression-level=moderate"
                    : " noise-suppression=false";
  }
  pipeline += " ! appsink name=capture sync=false emit-signals=true";
  dev = parse(pipeline, false);
  if (!video && d->mix.echo) {
    // Both branches run synchronously on the microphone clock
    g_autoptr(GstElement) ref =
        gst_bin_get_by_name(GST_BIN(dev), probe.c_str());
    g_autoptr(GstPad) pad = gst_element_get_static_pad(ref, "sink");
    gst_pad_add_probe(
        pad,
        GstPadProbeType(GST_PAD_PROBE_TYPE_BUFFER |
                        GST_PAD_PROBE_TYPE_QUERY_UPSTREAM),
        [](GstPad *, GstPadProbeInfo *info, gpointer data) {
          if (GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_BUFFER) {
            return static_cast<Echo *>(data)->reference(info);
          } else if (GST_QUERY_TYPE(GST_PAD_PROBE_INFO_QUERY(info)) ==
                     GST_QUERY_LATENCY) {
            // The in-memory reference is already aligned to capture time
            gst_query_set_latency(GST_PAD_PROBE_INFO_QUERY(info), FALSE, 0,
                                  GST_CLOCK_TIME_NONE);
            return GST_PAD_PROBE_HANDLED;
          }
          return GST_PAD_PROBE_OK;
        },
        d->mix.echo.get(), nullptr);
  }
  watch(dev, d->events, channel);
  auto *input = GST_ELEMENT(gst_object_ref(d->input[channel]));
  auto *ctx = new Context{d->events, channel, input, key};
  if (!video)
    ctx->echo = d->mix.echo.get();
  ctx->stereo = d->stereo;
  ctx->lossless = channel == 2 && d->lossless;
  if (channel == 2)
    ctx->screen = share ? std::move(share) : new_screen_share();
  samples(dev, "capture", ctx);
  if (channel == 2) {
    g_autoptr(GstElement) convert =
        gst_bin_get_by_name(GST_BIN(dev), "screenconvert");
    g_autoptr(GstPad) pad = gst_element_get_static_pad(convert, "sink");
    // Drop before scaling, without catching up on missed frames after idle
    gst_pad_add_probe(
        pad, GST_PAD_PROBE_TYPE_BUFFER,
        [](GstPad *pad, GstPadProbeInfo *info, gpointer data) {
          auto &motion = *static_cast<Motion *>(data);
          const auto now = g_get_monotonic_time();
          if (motion.pacing.resume.load() > now)
            return GST_PAD_PROBE_DROP;
#ifdef JITSI_NATIVE_TCP_QUEUE
          if (motion.backlogged(motion.pacing.tcp.unsent(), now))
            return GST_PAD_PROBE_DROP;
#endif
          auto &next = motion.next;
          auto *buffer = GST_PAD_PROBE_INFO_BUFFER(info);
          const auto pts = GST_BUFFER_PTS(buffer);
          {
            QMutexLocker lock(&motion.share->lock);
            if (motion.share->paused) {
              next = 0;
              if (!motion.share->repeatDue(pts) &&
                  !g_object_get_data(G_OBJECT(motion.input), "screen-refresh"))
                return GST_PAD_PROBE_DROP;
              return GST_PAD_PROBE_OK;
            }
          }
          if (!GST_CLOCK_TIME_IS_VALID(pts))
            return GST_PAD_PROBE_OK;
          if (!next || pts + GST_SECOND / 8 + GST_MSECOND < next ||
              pts >= next + GST_SECOND / 30)
            next = pts;
          if (pts + GST_MSECOND < next)
            return GST_PAD_PROBE_DROP;
          next += GST_SECOND / std::min(motion.fps(pad, buffer, pts),
                                        motion.pacing.fps.load());
          return GST_PAD_PROBE_OK;
        },
        new Motion{d->up.pacing, ctx->screen, input},
        [](gpointer p) { delete static_cast<Motion *>(p); });
    // The encoder survives a stopped share and may still reference its frames
    {
      QMutexLocker guard(&d->up.lock);
      d->sampleTime = g_get_monotonic_time();
      d->up.starts.clear();
      d->up.nextKey = GST_CLOCK_TIME_NONE;
      d->up.pacing.resume = 0;
      d->up.frames = d->up.bytes = d->up.peakBytes = 0;
      d->up.encodeUs = d->up.height = 0;
    }
    refresh_screen();
  }
  try {
    start(dev);
  } catch (...) {
    stop(dev);
    throw;
  }
}
