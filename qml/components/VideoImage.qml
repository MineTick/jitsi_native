import QtQuick

Image {
    id: root
    required property string frame
    anchors.fill: parent
    source: width > 0 && height > 0 ? frame : ""
    sourceSize: Qt.size(width, height)
    fillMode: Image.PreserveAspectFit
    cache: false
}
