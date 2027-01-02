#include "jitsi-native/src/audio.h"
#include "jitsi-native/src/media.cxx.h"
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QSettings>
#include <gst/app/gstappsrc.h>
#include <stdexcept>
#include <string>

namespace {
#ifdef Q_OS_MACOS
constexpr auto providerName = "osxaudiodeviceprovider";
constexpr auto deviceId = "unique-id";
#else
constexpr auto providerName = "pulsedeviceprovider";
constexpr auto deviceId = "internal-name";
#endif

QSettings settings() {
  return QSettings(QSettings::IniFormat, QSettings::UserScope, "jitsi-native",
                   "audio");
}

QJsonObject devices() {
  QJsonArray inputs, outputs;
  g_autoptr(GstDeviceProvider) provider =
      gst_device_provider_factory_get_by_name(providerName);
  if (provider) {
    auto *list = gst_device_provider_get_devices(provider);
    for (auto *item = list; item; item = item->next) {
      auto *dev = GST_DEVICE(item->data);
      g_autofree char *id = nullptr;
      g_object_get(dev, deviceId, &id, nullptr);
      const bool input = gst_device_has_classes(dev, "Audio/Source");
      if (!id || !*id || (input && g_str_has_suffix(id, ".monitor")))
        continue;
      g_autofree char *label = gst_device_get_display_name(dev);
      (input ? inputs : outputs)
          .append(QJsonObject{{"id", id}, {"name", label ? label : id}});
    }
    g_list_free_full(list, gst_object_unref);
  }
  return {{"inputs", inputs}, {"outputs", outputs}};
}

QByteArray target(bool input) {
  auto saved = settings().value(input ? "input" : "output").toByteArray();
  if (!saved.isEmpty()) {
    const auto list = devices()[input ? "inputs" : "outputs"].toArray();
    for (const auto &device : list)
      if (device.toObject()["id"].toString().toUtf8() == saved)
        return saved;
  }
  return {};
}
} // namespace

AudioOptions audio_options() {
  auto prefs = settings();
  return {prefs.value("bitrate", 96000).toUInt(),
          prefs.value("stereo", false).toBool(),
          prefs.value("red", false).toBool(),
          prefs.value("echoCancel", false).toBool(),
          prefs.value("noiseSuppression", false).toBool(),
          prefs.value("autoMic", false).toBool()};
}

rust::String audio_devices() {
  auto prefs = settings();
  auto list = devices();
  list["input"] = prefs.value("input").toString();
  list["output"] = prefs.value("output").toString();
  list["sounds"] = prefs.value("sounds", true).toBool();
  list["chatSounds"] = prefs.value("chatSounds", true).toBool();
  auto options = audio_options();
  list["bitrate"] = int(options.bitrate);
  list["stereo"] = options.stereo;
  list["red"] = options.red;
  list["echoCancel"] = options.echo_cancel;
  list["noiseSuppression"] = options.noise_suppression;
  list["autoMic"] = options.auto_mic;
  auto json = QJsonDocument(list).toJson(QJsonDocument::Compact);
  return rust::String(json.constData(), json.size());
}

AudioChange save_audio_devices(rust::Str input, rust::Str output, bool sounds,
                               bool chat_sounds, AudioOptions options) {
  auto prefs = settings();
  auto set = [&](const char *key, rust::Str value) {
    auto name = QString::fromUtf8(value.data(), value.size());
    if (prefs.value(key).toString() == name)
      return false;
    prefs.setValue(key, name);
    return true;
  };
  AudioChange change{set("input", input), set("output", output)};
  prefs.setValue("sounds", sounds);
  prefs.setValue("chatSounds", chat_sounds);
  prefs.setValue("bitrate", options.bitrate);
  prefs.setValue("stereo", options.stereo);
  prefs.setValue("red", options.red);
  prefs.setValue("echoCancel", options.echo_cancel);
  prefs.setValue("noiseSuppression", options.noise_suppression);
  prefs.setValue("autoMic", options.auto_mic);
  prefs.sync();
  if (prefs.status() != QSettings::NoError)
    throw std::runtime_error("Не удалось сохранить настройки звука");
  return change;
}

#ifdef Q_OS_MACOS
void watch_audio(GstElement *pipeline) {
  g_autoptr(GstElement) mic =
      gst_bin_get_by_name(GST_BIN(pipeline), "micDevice");
  g_autoptr(GstElement) speaker =
      gst_bin_get_by_name(GST_BIN(pipeline), "speakerDevice");
  if (mic || speaker) {
    const auto id = target(mic != nullptr);
    g_object_set(mic ? mic : speaker, deviceId,
                 id.isEmpty() ? nullptr : id.constData(), nullptr);
  }
}

void switch_audio(GstElement *pipeline, bool) {
  if (!pipeline)
    return;
  // Core Audio selects the device when it creates the ring buffer
  gst_element_set_state(pipeline, GST_STATE_NULL);
  watch_audio(pipeline);
  gst_element_set_state(pipeline, GST_STATE_PLAYING);
}
#else
void watch_audio(GstElement *pipeline) {
  // Autoaudio chooses its actual source or sink during the transition to READY
  auto added = [](GstBin *, GstBin *, GstElement *child, gpointer) {
    auto *factory = gst_element_get_factory(child);
    if (!factory)
      return;
    auto *name = GST_OBJECT_NAME(factory);
    bool input = g_str_equal(name, "pulsesrc");
    if (input || g_str_equal(name, "pulsesink")) {
      if (!input)
        g_object_set(child, "buffer-time", gint64(100000), "latency-time",
                     gint64(10000), nullptr);
      auto device = target(input);
      if (!device.isEmpty())
        g_object_set(child, "device", device.constData(), nullptr);
    }
  };
  g_signal_connect(pipeline, "deep-element-added", G_CALLBACK(+added), nullptr);
}

void switch_audio(GstElement *pipeline, bool input) {
  if (!pipeline)
    return;
  auto device = target(input);
  if (device.isEmpty())
    device = input ? "@DEFAULT_SOURCE@" : "@DEFAULT_SINK@";
  g_autoptr(GstIterator) it = gst_bin_iterate_all_by_element_factory_name(
      GST_BIN(pipeline), input ? "pulsesrc" : "pulsesink");
  auto move = [](const GValue *value, gpointer id) {
    g_object_set(g_value_get_object(value), "device", id, nullptr);
  };
  while (gst_iterator_foreach(it, move, device.data()) == GST_ITERATOR_RESYNC)
    gst_iterator_resync(it);
}
#endif

bool soundEnabled(bool chat) {
  return settings().value(chat ? "chatSounds" : "sounds", true).toBool();
}

void play_sound(rust::Slice<const uint8_t> wav, bool chat) {
  if (!soundEnabled(chat))
    return;
  g_autoptr(GError) error = nullptr;
  const auto sound = std::string("appsrc name=chime caps=audio/x-wav ! "
                                 "wavparse ! audioconvert ! audioresample ! ") +
                     audioSink;
  g_autoptr(GstElement) pipeline = gst_parse_launch(sound.c_str(), &error);
  if (error || !pipeline) {
    g_warning("Уведомление: %s",
              error ? error->message : "не удалось создать проигрыватель");
    return;
  }
  watch_audio(pipeline);
  g_autoptr(GstElement) source =
      gst_bin_get_by_name(GST_BIN(pipeline), "chime");
  g_autoptr(GstBus) bus = gst_element_get_bus(pipeline);
  const bool started = gst_element_set_state(pipeline, GST_STATE_PLAYING) !=
                       GST_STATE_CHANGE_FAILURE;
  auto flow = GST_FLOW_ERROR;
  if (started) {
    auto *buffer = gst_buffer_new_memdup(wav.data(), wav.size());
    flow = gst_app_src_push_buffer(GST_APP_SRC(source), buffer);
    if (flow == GST_FLOW_OK)
      flow = gst_app_src_end_of_stream(GST_APP_SRC(source));
  }
  g_autoptr(GstMessage) result = gst_bus_timed_pop_filtered(
      bus, flow == GST_FLOW_OK ? 2 * GST_SECOND : 0,
      GstMessageType(GST_MESSAGE_ERROR | GST_MESSAGE_EOS));
  gst_element_set_state(pipeline, GST_STATE_NULL);
  if (result && GST_MESSAGE_TYPE(result) == GST_MESSAGE_ERROR) {
    gst_message_parse_error(result, &error, nullptr);
    g_warning("Уведомление: %s", error->message);
  } else if (!started) {
    g_warning("Уведомление: не удалось запустить вывод звука");
  } else if (flow != GST_FLOW_OK) {
    g_warning("Уведомление: ошибка передачи звука (%s)",
              gst_flow_get_name(flow));
  } else if (!result) {
    g_warning("Уведомление: истекло время ожидания вывода звука");
  }
}
