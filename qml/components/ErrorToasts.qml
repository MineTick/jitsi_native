pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic

Column {
    id: root
    spacing: Theme.spacingS

    function show(message: string, icon: string) {
        if (!message)
            return
        for (let i = 0; i < errors.count; ++i)
            if (errors.get(i).message === message)
                return
        if (errors.count >= 3)
            errors.remove(0)
        errors.append({message, icon})
    }

    ListModel { id: errors }
    Repeater {
        model: errors
        delegate: Rectangle {
            id: toast
            required property int index
            required property string message
            required property string icon
            objectName: "errorToast"
            anchors.horizontalCenter: parent.horizontalCenter
            width: Math.min(root.width, 510, notice.implicitWidth + 94)
            height: Math.max(50, notice.implicitHeight + 24)
            radius: 14
            color: "#29292e"
            border.color: "#505055"
            visible: opacity > 0
            opacity: timeout.running ? 1 : 0
            transform: Translate { y: 12 * (1 - toast.opacity) }
            Component.onCompleted: timeout.start()
            Behavior on opacity {
                SequentialAnimation {
                    Tween { duration: timeout.running ? Theme.durationReveal : Theme.durationDismiss }
                    ScriptAction { script: if (!timeout.running && toast.index >= 0) errors.remove(toast.index) }
                }
            }
            Timer { id: timeout; interval: 4000 }
            Glyph {
                anchors { left: parent.left; leftMargin: 15; verticalCenter: parent.verticalCenter }
                name: toast.icon
                color: toast.icon === "check" ? "#76e5bb" : "#ffaaaa"
                size: Theme.iconSizeS
            }
            Label {
                id: notice
                text: toast.message
                width: parent.width - 94
                anchors { left: parent.left; leftMargin: 46; verticalCenter: parent.verticalCenter }
                color: "white"
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                maximumLineCount: 3
                elide: Text.ElideRight
                Accessible.role: Accessible.AlertMessage
            }
            IconButton {
                objectName: "dismiss"
                anchors { right: parent.right; rightMargin: 4; verticalCenter: parent.verticalCenter }
                iconName: "close"
                iconSize: 18
                text: qsTr("Закрыть уведомление")
                onClicked: timeout.stop()
            }
        }
    }
}
