#include "display.h"
#include "jitsi-native/src/native.h"
#include "jitsi-native/src/ui.cxxqt.h"
#include <QBuffer>
#include <QClipboard>
#include <QDateTime>
#include <QDir>
#include <QFontDatabase>
#include <QGuiApplication>
#include <QImageReader>
#include <QQmlApplicationEngine>
#include <QQuickImageProvider>
#include <QQuickWindow>
#include <QSaveFile>
#include <QScreen>
#include <QStandardPaths>
#include <QStyleHints>
#include <QTimer>
#include <QUuid>
#include <clocale>

#ifdef Q_OS_MACOS
#include <QtPlugin>
Q_IMPORT_PLUGIN(QDarwinMicrophonePermissionPlugin)
Q_IMPORT_PLUGIN(QDarwinCameraPermissionPlugin)
#endif

QImage video_frame(quint32 id, QSize requested = {});

bool save_download(rust::Str path, rust::Slice<const uint8_t> data) {
  QSaveFile file(QString::fromUtf8(path.data(), path.size()));
  return file.open(QIODevice::WriteOnly) &&
         file.write(reinterpret_cast<const char *>(data.data()), data.size()) ==
             qint64(data.size()) &&
         file.commit();
}

rust::String preview_image(rust::Slice<const uint8_t> data) {
  QBuffer input;
  input.setData(QByteArray::fromRawData(
      reinterpret_cast<const char *>(data.data()), data.size()));
  input.open(QIODevice::ReadOnly);
  QImageReader reader(&input);
  const auto format = reader.format();
  if (format != "png" && format != "jpeg" && format != "webp" &&
      format != "gif")
    return {};
  const auto size = reader.size();
  if (size.isEmpty() || qint64(size.width()) * size.height() > 32000000)
    return {};
  reader.setAutoTransform(true);
  if (size.width() > 1024 || size.height() > 1024)
    reader.setScaledSize(size.scaled(1024, 1024, Qt::KeepAspectRatio));
  QBuffer output;
  output.open(QIODevice::WriteOnly);
  if (!reader.read().save(&output, "PNG"))
    return {};
  const auto encoded = output.data().toBase64();
  return rust::String(encoded.constData(), encoded.size());
}

QString save_frame(uint32_t ssrc) {
  const auto image = video_frame(ssrc);
  const auto dir =
      QStandardPaths::writableLocation(QStandardPaths::PicturesLocation);
  if (image.isNull() || dir.isEmpty() || !QDir().mkpath(dir))
    return {};
  const auto name =
      QDateTime::currentDateTime().toString("yyyy-MM-dd_HH-mm-ss-zzz");
  QSaveFile file(dir + "/Jitsi-" + name + "-" +
                 QUuid::createUuid().toString(QUuid::Id128).left(6) + ".png");
  if (!file.open(QIODevice::WriteOnly) || !image.save(&file, "PNG") ||
      !file.commit())
    return {};
  return file.fileName();
}
#ifdef JITSI_WAYLAND_PIP
std::unique_ptr<QObject> install_pip(QGuiApplication &app);
#endif

void copy_text(const QString &link) {
  QGuiApplication::clipboard()->setText(link);
}

QImage clipboard_image() { return QGuiApplication::clipboard()->image(); }

QByteArray screenshot_png(const QImage &image, bool preview) {
  if (image.isNull() || qint64(image.width()) * image.height() > 32000000)
    return {};
  const auto scaled = preview && (image.width() > 512 || image.height() > 512)
                          ? image.scaled(512, 512, Qt::KeepAspectRatio,
                                         Qt::SmoothTransformation)
                          : image;
  const auto rgba = scaled.convertToFormat(QImage::Format_RGBA8888);
  if (rgba.isNull())
    return {};
  // Send only pixels, without any text metadata from the clipboard.
  const QImage pixels(rgba.constBits(), rgba.width(), rgba.height(),
                      rgba.bytesPerLine(), rgba.format());
  QBuffer output;
  if (!output.open(QIODevice::WriteOnly) || !pixels.save(&output, "PNG"))
    return {};
  return output.data();
}

QString random_room() {
  return QUuid::createUuid().toString(QUuid::WithoutBraces);
}

QString udp_hint_path() {
  const auto dir =
      QStandardPaths::writableLocation(QStandardPaths::CacheLocation);
  if (dir.isEmpty() || !QDir().mkpath(dir))
    return {};
  return dir + "/last-udp";
}

class Frames final : public QQuickImageProvider {
public:
  Frames() : QQuickImageProvider(Image) {}
  QImage requestImage(const QString &id, QSize *size,
                      const QSize &requested) override {
    auto img = video_frame(id.section('/', 0, 0).toUInt(), requested);
    if (size)
      *size = img.size();
    return img;
  }
};

int32_t frame_height(uint32_t id, int32_t width, int32_t height) {
  return Frames()
      .requestImage(QString::number(id), nullptr, {width, height})
      .height();
}

static void setupEmojiFont() {
  const auto path = QStandardPaths::locate(QStandardPaths::GenericDataLocation,
                                           "jitsi-native/AppleColorEmoji.ttf");
  QString family = QStringLiteral("Apple Color Emoji");
  if (!path.isEmpty()) {
    const auto id = QFontDatabase::addApplicationFont(path);
    const auto names = QFontDatabase::applicationFontFamilies(id);
    if (names.isEmpty()) {
      qWarning("Не удалось загрузить Apple Color Emoji");
      return;
    }
    family = names.first();
  } else if (!QFontDatabase::hasFamily(family)) {
    return;
  }
#if QT_VERSION >= QT_VERSION_CHECK(6, 9, 0)
  QFontDatabase::addApplicationEmojiFontFamily(family);
#else
  QFontDatabase::addApplicationFallbackFontFamily(QChar::Script_Common, family);
#endif
}

static constexpr bool differentRefreshRates(qreal a, qreal b) {
  return qRound(a) != qRound(b);
}

static_assert(!differentRefreshRates(59.94, 60));
static_assert(differentRefreshRates(99.94, 200));

static void configureAnimationDriver() {
  const auto screens = QGuiApplication::screens();
  if (screens.size() < 2 ||
      qEnvironmentVariableIsSet("QSG_USE_SIMPLE_ANIMATION_DRIVER") ||
      qEnvironmentVariableIsSet("QSG_FIXED_ANIMATION_STEP"))
    return;

  // Qt Quick can use the primary screen's frame interval on other screens
  const auto hz = screens.first()->refreshRate();
  for (const auto *screen : screens) {
    if (differentRefreshRates(hz, screen->refreshRate())) {
      qputenv("QSG_USE_SIMPLE_ANIMATION_DRIVER", "1");
      return;
    }
  }
}

int run_desktop(bool check) {
  static int argc = 1;
  static char name[] = "jitsi-native";
  static char *argv[] = {name, nullptr};
  QGuiApplication::setDesktopFileName(name);
  QGuiApplication app(argc, argv);
  configureAnimationDriver();
#ifdef JITSI_WAYLAND_PIP
  auto pip = install_pip(app);
#endif
  app.setApplicationName("Jitsi Native");
  app.setApplicationVersion(QStringLiteral(JITSI_VERSION));
  setupEmojiFont();
  app.styleHints()->setColorScheme(Qt::ColorScheme::Dark);
  QQuickWindow::setTextRenderType(QQuickWindow::NativeTextRendering);
  std::setlocale(LC_NUMERIC, "C");

  Conference conference;
  DisplayInhibitor display;
  QObject::connect(&conference, &Conference::inhibit_displayChanged, &display,
                   [&] { display.setActive(conference.getInhibit_display()); });
  QQmlApplicationEngine engine;
  engine.addImageProvider("video", new Frames);
  engine.setInitialProperties(
      {{"backend", QVariant::fromValue(&conference)}, {"visible", !check}});
  engine.load(QUrl("qrc:/qml/main.qml"));
  if (engine.rootObjects().isEmpty())
    return 1;
  return check ? 0 : app.exec();
}
