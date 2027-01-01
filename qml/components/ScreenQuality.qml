pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic

IconButton {
    id: root
    required property var session
    readonly property int heightLimit: session.screenHeight
    objectName: "quality"
    text: qsTr("Качество трансляций")
    backgroundColor: menu.visible ? Theme.accentHover : hovered ? Theme.controlHover : Theme.backgroundTertiary
    contentItem: Label {
        text: root.heightLimit ? String(root.heightLimit) : "HD"
        font.pixelSize: 13
        font.weight: Font.DemiBold
        color: "white"
        verticalAlignment: Text.AlignVCenter
        horizontalAlignment: Text.AlignHCenter
    }
    onClicked: menu.open()
    Popup {
        id: menu
        x: Math.round((root.width - width) / 2)
        y: -height - 12
        width: 292
        padding: 10
        focus: true
        transformOrigin: Item.Bottom
        background: Rectangle { radius: 16; color: "#1d1d1f"; border.color: "#444" }
        enter: Transition {
            Tween { property: "opacity"; from: 0; to: 1; duration: Theme.durationReveal }
            Tween { property: "scale"; from: 0.94; to: 1; duration: Theme.durationReveal }
        }
        exit: Transition {
            Tween { property: "opacity"; to: 0; duration: Theme.durationDismiss }
            Tween { property: "scale"; to: 0.97; duration: Theme.durationDismiss }
        }
        contentItem: Column {
            spacing: 4
            Label {
                text: root.text
                padding: 10
                font.pixelSize: 17
                font.weight: Font.DemiBold
                color: "white"
            }
            Repeater {
                model: [0, 360, 720, 900, 1080]
                ActionButton {
                    required property int index
                    required property int modelData
                    readonly property bool selected: modelData === root.heightLimit
                    objectName: "quality" + modelData
                    width: parent.width
                    flat: !selected
                    text: [qsTr("По умолчанию"), qsTr("360p · экономия"), "720p · HD", qsTr("900p · баланс"), "1080p · Full HD"][index]
                    icon.source: selected ? "../icons/check.svg" : ""
                    icon.color: "white"
                    Accessible.checkable: true
                    Accessible.checked: selected
                    onClicked: {
                        root.session.setQuality(modelData)
                        menu.close()
                    }
                }
            }
            Label {
                width: parent.width
                padding: 10
                color: "#c5c6d5"
                font.pixelSize: 13
                wrapMode: Text.Wrap
                text: root.session.codec.h264 === 31 ? qsTr("Сервер согласовал H.264 до 720p. Выбранное качество приёма сохраняется.")
                    : root.heightLimit ? qsTr("Показ экрана до 30 кадров/с. Приём зависит от источника и сервера.")
                                       : qsTr("Показ экрана в 720p до 30 кадров/с. Приём до 1080p.")
            }
        }
    }
}
