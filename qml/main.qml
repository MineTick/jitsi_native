pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Dialogs as Dialogs
import QtMultimedia
import "components"

ClientWindow {
    id: root
    required property var backend
    property Component audioDevices: MediaDevices {}
    property real meetingProgress: callState.joined && room.status === Loader.Ready ? 1 : 0
    property var logFile: Dialogs.FileDialog {
        property string snapshot
        objectName: "diagnosticsFile"
        parentWindow: root
        title: qsTr("Сохранить лог связи")
        fileMode: Dialogs.FileDialog.SaveFile
        defaultSuffix: "txt"
        onAccepted: {
            if (root.backend.save_diagnostics(selectedFile.toString(), snapshot))
                callState.notice(qsTr("Лог связи сохранён"))
            else
                callState.warning(qsTr("Не удалось сохранить лог связи"))
            snapshot = ""
        }
        onRejected: snapshot = ""
    }
    title: qsTr("Jitsi Native")
    visible: true
    width: 1080
    height: 660
    minimumWidth: 760
    minimumHeight: 540
    color: Theme.background

    Behavior on meetingProgress {
        id: transition
        Tween { duration: transition.targetValue ? Theme.durationReveal : Theme.durationDismiss }
    }

    Binding {
        target: root.backend
        property: "inhibit_display"
        value: callState.inhibitDisplay
    }

    Session {
        id: callState
        backend: root.backend
        onCameraError: message => notices.show(message || qsTr("Камера недоступна"), "hidden")
        onWarning: message => notices.show(message, "alert")
        onNotice: message => notices.show(message, "check")
        onQuitRequested: Qt.callLater(root.close)
        onSaveDiagnosticsRequested: (destination, snapshot) => {
            const dialog = root.logFile
            if (dialog.visible)
                return
            dialog.snapshot = snapshot
            dialog.selectedFile = destination
            dialog.open()
        }
    }
    Loader {
        id: audio
        active: callState.joined
        sourceComponent: root.audioDevices
    }
    Loader {
        active: !!audio.item
        sourceComponent: AudioRoutes { session: callState; devices: audio.item }
    }
    JoinView {
        id: lobby
        anchors.fill: parent
        session: callState
        opacity: entrance * Math.max(0, 1 - root.meetingProgress * 1.65)
        transform: Translate {
            x: -40 * root.meetingProgress
            y: 16 * (1 - lobby.entrance)
        }
        visible: opacity > 0
        enabled: !callState.joined && !lobby.updates.installing
    }
    Loader {
        id: room
        anchors.fill: parent
        active: callState.joined || root.meetingProgress > 0
        enabled: callState.joined && opacity > 0
        opacity: Math.max(0, 1 - (1 - root.meetingProgress) * 1.65)
        transform: Translate { x: 48 * (1 - root.meetingProgress) }
        sourceComponent: Meeting { session: callState }
    }
    ErrorToasts {
        id: notices
        parent: Overlay.overlay
        z: 1000
        width: parent.width - 40
        anchors {
            horizontalCenter: parent.horizontalCenter
            bottom: parent.bottom
            bottomMargin: callState.joined ? 86 : 20
        }
    }
    onClosing: (event) => {
        if (callState.busy) {
            event.accepted = false
            callState.quitting = true
            root.backend.leave()
        } else if (lobby.updates.waitOnExit()) {
            event.accepted = false
        }
    }
}
