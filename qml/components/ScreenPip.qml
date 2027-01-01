import QtQuick

Window {
    id: root
    required property string frame
    objectName: "screenPipWindow"
    transientParent: null
    flags: Qt.Window | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint
    color: Theme.background
    width: 480
    height: 270
    minimumWidth: 210
    minimumHeight: 120
    VideoImage { frame: root.frame }
    MouseArea {
        anchors.fill: parent
        cursorShape: Qt.SizeAllCursor
        onPressed: root.startSystemMove()
    }
    IconButton {
        anchors { right: parent.right; top: parent.top; margins: 8 }
        text: qsTr("Закрыть окно")
        iconName: "close"
        iconSize: Theme.iconSizeS
        implicitWidth: 34
        implicitHeight: 34
        backgroundColor: "#b3040404"
        opacity: hover.hovered || visualFocus ? 1 : 0
        Behavior on opacity { Tween {} }
        onClicked: root.close()
    }
    HoverHandler { id: hover }
    MouseArea {
        anchors { right: parent.right; bottom: parent.bottom }
        width: 24
        height: 24
        cursorShape: Qt.SizeFDiagCursor
        onPressed: root.startSystemResize(Qt.RightEdge | Qt.BottomEdge)
        Rectangle {
            anchors { bottom: parent.bottom; right: parent.right; margins: 7 }
            width: 13
            height: 2
            radius: 1
            color: "#bbffffff"
            rotation: -45
            opacity: hover.hovered ? 1 : 0
            Behavior on opacity { Tween {} }
        }
    }
    Shortcut { sequence: "Escape"; onActivated: root.close() }
}
