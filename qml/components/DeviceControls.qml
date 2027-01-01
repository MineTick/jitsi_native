pragma ComponentBehavior: Bound
import QtQuick
import QtCore

Row {
    id: root
    required property var session
    spacing: Theme.spacingM

    MicrophonePermission { id: micAccess }
    CameraPermission { id: cameraAccess }

    component Toggle: IconButton {
        required property bool active
        required property var permission
        property bool requesting: false
        readonly property int access: permission?.status ?? Qt.PermissionStatus.Granted
        signal changeRequested()
        iconColor: active ? "#171822" : "white"
        backgroundColor: active ? "#eee" : hovered ? Theme.controlHover : Theme.backgroundTertiary
        onClicked: if (!requesting) change()
        onAccessChanged: {
            if (!requesting)
                return
            requesting = false
            if (visible && enabled && !active)
                change()
        }
        function change() {
            if (active || access === Qt.PermissionStatus.Granted) {
                changeRequested()
            } else if (access === Qt.PermissionStatus.Undetermined) {
                requesting = true
                permission.request()
            } else {
                root.session.warning(qsTr("Разрешите доступ в настройках конфиденциальности macOS"))
            }
        }
    }

    Toggle {
        objectName: "toggleMic"
        active: root.session.mic
        permission: Qt.platform.os === "osx" ? micAccess : null
        iconName: active ? "mic" : "muted"
        text: active ? qsTr("Выключить микрофон") : qsTr("Включить микрофон")
        onChangeRequested: root.session.devices(!active, root.session.camera)
    }
    Toggle {
        objectName: "toggleCamera"
        active: root.session.camera
        permission: Qt.platform.os === "osx" ? cameraAccess : null
        iconName: active ? "camera" : "hidden"
        text: active ? qsTr("Выключить камеру") : qsTr("Включить камеру")
        onChangeRequested: root.session.devices(root.session.mic, !active)
    }
    IconButton {
        objectName: "audioSettings"
        iconName: "settings"
        iconSize: 22
        text: qsTr("Настройки звонка")
        backgroundColor: hovered ? Theme.controlHover : Theme.backgroundTertiary
        onClicked: settings.active = true
    }
    Loader {
        id: settings
        active: false
        sourceComponent: AudioDialog {
            session: root.session
            onClosed: settings.active = false
        }
    }
}
