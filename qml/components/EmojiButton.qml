import QtQuick
import QtQuick.Controls.Basic

AbstractButton {
    id: root
    required property string emoji
    property bool mine: false
    property int count: 0
    text: emoji + (count ? "  " + count : "")
    font.pixelSize: count ? 26 : 38
    implicitWidth: count ? symbols.implicitWidth + 18 : implicitHeight
    implicitHeight: count ? 36 : 50
    scale: down ? 0.9 : hovered ? 1.06 : 1
    Accessible.description: mine ? qsTr("Снять реакцию") : ""
    Behavior on scale { Theme.QuickFeedback {} }
    Row {
        id: symbols
        anchors.centerIn: parent
        spacing: 6
        Label {
            text: root.emoji
            font.pixelSize: root.font.pixelSize
            anchors.verticalCenter: parent.verticalCenter
        }
        Label {
            visible: root.count > 0
            text: root.count
            color: "white"
            font.pixelSize: 13
            anchors.verticalCenter: parent.verticalCenter
        }
    }
    background: Rectangle {
        radius: height / 2
        color: root.mine ? "#193b68" : root.hovered ? "#434343" : root.count ? Theme.backgroundTertiary : "transparent"
        border.color: root.visualFocus ? "white" : root.mine ? "#589bff" : "transparent"
        Behavior on color { Tween {} }
    }
}
