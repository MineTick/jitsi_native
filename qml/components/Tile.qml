pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic

AbstractButton {
    id: root
    required property string name
    required property string frame
    required property bool muted
    required property bool local
    required property bool screen
    required property bool moderator
    required property bool hand
    required property bool member
    required property int level
    property bool expired: false
    readonly property bool compact: width < 116 || height < 86
    property real details: compact ? 0 : 1
    Behavior on details { Theme.QuickFeedback {} }
    readonly property bool live: frame !== "" && !expired && video.status === Image.Ready
    property real muteProgress: muted ? 1 : 0
    property real voiceProgress: level > 0 ? 1 : 0
    property bool poppedOut: false
    property bool paused: false
    property var session: null
    property string streamKey
    property alias network: connection
    signal options()
    signal popOut()
    Behavior on muteProgress { Tween {} }
    Behavior on voiceProgress { Tween { duration: root.level > 0 ? Theme.durationFast : Theme.durationDismiss } }
    implicitWidth: 0
    implicitHeight: 0
    padding: 0
    Accessible.name: caption.text + (moderator ? qsTr(", модератор") : "") + (hand ? qsTr(", рука поднята") : "")
                     + (muted ? qsTr(", микрофон выключен") : level > 0 ? qsTr(", говорит") : "")
    Accessible.description: connection.visible ? connection.detail : ""
    ToolTip.visible: compact && (hovered || visualFocus)
    ToolTip.text: Accessible.name

    background: Rectangle {
        color: root.down ? "#383838" : Theme.backgroundTertiary
        radius: 14
        border.color: root.hand ? "#ffd600" : root.visualFocus ? Theme.accent : root.hovered ? "#666666" : "transparent"
        border.width: root.hand ? 2 : 1
        Behavior on color { Tween {} }
        Behavior on border.color { Tween {} }
    }

    contentItem: Item {
        clip: root.compact
        Rectangle {
            anchors.centerIn: avatar
            width: avatar.width * (1.09 + root.level * 0.0014)
            height: width
            radius: width / 2
            color: avatar.accent
            opacity: root.voiceProgress * avatar.opacity * 0.24
            visible: opacity > 0
            Behavior on width { Tween {} }
        }
        Avatar {
            id: avatar
            name: root.name
            anchors.centerIn: parent
            width: Math.min(108, Math.min(parent.width, parent.height) * (0.62 - 0.32 * root.details))
            height: width
            opacity: root.screen ? 0 : 1 - video.opacity
            scale: 0.9 + opacity * 0.1
            visible: opacity > 0
        }
        Column {
            anchors.centerIn: parent
            spacing: 10
            opacity: root.screen ? 1 - video.opacity : 0
            visible: opacity > 0
            Glyph { anchors.horizontalCenter: parent.horizontalCenter; name: "screen"; size: Theme.iconSizeL; color: "#99bbf3" }
            Label {
                text: root.paused ? qsTr("Приём выключен") : qsTr("Ожидание трансляции...")
                color: "#c5c6d5"
                visible: root.width > implicitWidth + 16 && root.height > 142
            }
        }
        VideoImage {
            id: video
            frame: root.frame
            opacity: root.live ? 1 : 0
            Behavior on opacity { Tween {} }
            mirror: root.local
        }
        Loader {
            anchors.centerIn: video
            width: video.paintedWidth
            height: video.paintedHeight
            active: pointer.visible
            sourceComponent: ScreenMarks {
                session: root.session
                streamKey: root.streamKey
                enabled: pointer.checked
            }
        }
        Loader {
            anchors.fill: parent
            opacity: root.voiceProgress
            active: opacity > 0 && root.visible
            sourceComponent: SpeakerOutline { level: root.level; accent: avatar.accent }
        }
        Row {
            opacity: root.details
            visible: opacity > 0
            x: 10
            y: 10
            spacing: 6
            Rectangle {
                width: 30
                height: 30
                radius: Theme.radiusL
                color: "#cc040404"
                visible: root.moderator
                ToolTip.visible: hover.hovered
                ToolTip.text: qsTr("Модератор")
                Glyph { name: "shield"; size: 19; anchors.centerIn: parent }
                HoverHandler { id: hover }
            }
            Rectangle {
                width: 30
                height: 30
                radius: Theme.radiusL
                color: "#ffd600"
                scale: root.hand ? 1 : 0
                visible: scale > 0
                Behavior on scale { Tween { duration: root.hand ? Theme.durationReveal : Theme.durationDismiss } }
                Glyph { name: "hand"; size: 19; color: Theme.background; anchors.centerIn: parent }
            }
        }
        IconButton {
            id: pointer
            objectName: "pointer"
            anchors { right: parent.right; rightMargin: 88; top: parent.top; topMargin: 8 }
            opacity: root.details
            enabled: !root.compact
            visible: opacity > 0 && root.width >= 140 && root.screen && root.live && !!root.session
            checkable: true
            text: checked ? qsTr("Клик ставит метку, перетаскивание двигает указку") : qsTr("Общая указка для Jitsi Native")
            iconName: "pointer"
            iconSize: Theme.iconSizeS
            implicitWidth: 34
            implicitHeight: 34
            backgroundColor: checked ? Theme.accentHover : "#b3040404"
        }
        IconButton {
            objectName: "popOut"
            anchors { right: parent.right; rightMargin: 48; top: parent.top; topMargin: 8 }
            opacity: root.details
            enabled: !root.compact
            visible: opacity > 0 && root.screen && root.live
            text: root.poppedOut ? qsTr("Закрыть отдельное окно") : qsTr("Картинка в картинке")
            iconName: "pip"
            iconSize: Theme.iconSizeS
            implicitWidth: 34
            implicitHeight: 34
            backgroundColor: root.poppedOut ? Theme.accentHover : "#b3040404"
            onClicked: root.popOut()
        }
        IconButton {
            anchors { right: parent.right; top: parent.top; margins: 8 }
            opacity: root.details
            enabled: !root.compact
            visible: opacity > 0 && ((root.member && !root.local) || root.screen || root.live)
            text: root.screen || root.local ? qsTr("Действия с видео") : qsTr("Действия с участником")
            iconName: "more"
            iconSize: 19
            implicitWidth: 34
            implicitHeight: 34
            backgroundColor: "#99040404"
            onClicked: root.options()
        }
        Timer {
            id: stale
            interval: 3500
            running: !root.screen && root.frame !== ""
            onTriggered: root.expired = true
        }
        Connections {
            target: root
            function onFrameChanged() {
                root.expired = false
                if (!root.screen && root.frame !== "")
                    stale.restart()
                else
                    stale.stop()
            }
        }
        NetworkLevel {
            id: connection
            objectName: "networkLevel"
            anchors { right: parent.right; bottom: parent.bottom; margins: 10 }
            opacity: root.details
            visible: root.member && !root.screen && opacity > 0
            local: root.local
        }
        Rectangle {
            opacity: root.details
            visible: opacity > 0
            anchors {
                left: parent.left
                bottom: parent.bottom
                margins: 10
            }
            width: Math.min(parent.width - 20 - (connection.visible ? connection.width + 6 : 0),
                            caption.implicitWidth + 22 + 22 * root.muteProgress)
            height: 30
            radius: 7
            color: "#bc080811"
            Glyph {
                anchors {
                    left: parent.left
                    leftMargin: 9
                    verticalCenter: parent.verticalCenter
                }
                size: 16
                opacity: root.muteProgress
                scale: 0.75 + 0.25 * opacity
                name: "muted"
            }
            Label {
                id: caption
                objectName: "tileCaption"
                anchors {
                    fill: parent
                    leftMargin: 10 + 22 * root.muteProgress
                    rightMargin: 8
                }
                verticalAlignment: Text.AlignVCenter
                text: root.screen ? qsTr("Экран · %1").arg(root.name)
                      : root.local ? qsTr("%1 (вы)").arg(root.name) : root.name
                textFormat: Text.PlainText
                color: "white"
                elide: Text.ElideRight
            }
        }
    }
}
