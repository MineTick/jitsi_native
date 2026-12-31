#pragma once
#include <QObject>

#ifdef Q_OS_MACOS
#include <IOKit/pwr_mgt/IOPMLib.h>
#else
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingReply>
#endif

class DisplayInhibitor final : public QObject {
#ifdef Q_OS_MACOS
  IOPMAssertionID assertion = kIOPMNullAssertionID;

public:
  void setActive(bool active) {
    if (active == (assertion != kIOPMNullAssertionID))
      return;
    if (active) {
      if (IOPMAssertionCreateWithName(
              kIOPMAssertionTypePreventUserIdleDisplaySleep,
              kIOPMAssertionLevelOn, CFSTR("Jitsi Native call"),
              &assertion) != kIOReturnSuccess) {
        assertion = kIOPMNullAssertionID;
        qWarning("Cannot prevent display sleep");
      }
    } else {
      IOPMAssertionRelease(assertion);
      assertion = kIOPMNullAssertionID;
    }
  }
#else
  bool wanted = false;
  bool pending = false;
  QDBusMessage release;

  void request(bool portal) {
    const auto service = portal ? "org.freedesktop.portal.Desktop"
                                : "org.freedesktop.ScreenSaver";
    const auto path = portal ? "/org/freedesktop/portal/desktop"
                             : "/org/freedesktop/ScreenSaver";
    const auto interface = portal ? "org.freedesktop.portal.Inhibit" : service;
    auto call =
        QDBusMessage::createMethodCall(service, path, interface, "Inhibit");
    const auto reason = tr("Идёт звонок");
    if (portal)
      call << QString() << 8u << QVariantMap{{"reason", reason}}; // Idle only
    else
      call << QStringLiteral("Jitsi Native") << reason;
    pending = true;
    auto *watcher = new QDBusPendingCallWatcher(
        QDBusConnection::sessionBus().asyncCall(call), this);
    connect(watcher, &QDBusPendingCallWatcher::finished, this,
            [this, service, path, portal](QDBusPendingCallWatcher *reply) {
              reply->deleteLater();
              pending = false;
              if (portal) {
                QDBusPendingReply<QDBusObjectPath> handle = *reply;
                if (handle.isError()) {
                  qWarning("Cannot prevent display sleep: %s",
                           qPrintable(handle.error().message()));
                  return;
                }
                release = QDBusMessage::createMethodCall(
                    service, handle.value().path(),
                    "org.freedesktop.portal.Request", "Close");
              } else {
                QDBusPendingReply<uint> cookie = *reply;
                if (cookie.isError()) {
                  if (wanted)
                    request(true);
                  return;
                }
                release = QDBusMessage::createMethodCall(service, path, service,
                                                         "UnInhibit");
                release << cookie.value();
              }
              // The user may have left while the desktop was answering.
              if (!wanted)
                setActive(false);
            });
  }

public:
  void setActive(bool active) {
    wanted = active;
    if (active && !pending && release.type() == QDBusMessage::InvalidMessage)
      request(false);
    if (!active && release.type() != QDBusMessage::InvalidMessage) {
      QDBusConnection::sessionBus().send(release);
      release = {};
    }
  }
#endif
  ~DisplayInhibitor() override { setActive(false); }
};
