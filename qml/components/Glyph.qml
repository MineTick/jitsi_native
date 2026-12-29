import QtQuick
import QtQuick.Controls.impl

Item {
    id: root
    property string name: ""
    property int size: 22
    property color color: "white"
    implicitWidth: size
    implicitHeight: size
    Accessible.ignored: true

    IconImage {
        anchors.centerIn: parent
        color: root.color
        source: root.name ? "../icons/" + root.name + ".svg" : ""
        width: root.size
        height: root.size
        sourceSize: Qt.size(width, height)
    }
}
