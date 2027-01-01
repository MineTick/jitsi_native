pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

SlidingDialog {
    id: root
    required property var session
    readonly property var book: session.book
    required property string currentLink
    signal selected(string link)
    width: Math.min(540, parent.width - 40)
    height: Math.min(570, parent.height - 32)
    padding: 22

    function choose(link: string) {
        selected(link)
        accept()
    }

    Component.onCompleted: {
        const previous = book.clean(currentLink) || book.links[0]
        server.text = previous ? previous.slice(0, previous.lastIndexOf("/")) : "https://meet.hostpoint.ch"
        name.text = book.backend.generate_name()
        open()
        name.forceActiveFocus()
        name.selectAll()
    }

    contentItem: ColumnLayout {
        spacing: 10
        RowLayout {
            Label {
                text: qsTr("Новая комната")
                font.pixelSize: 22
                font.weight: Font.DemiBold
                color: "white"
                Layout.fillWidth: true
            }
            IconButton { iconName: "close"; text: qsTr("Закрыть"); onClicked: root.reject() }
        }
        ChromaticTextField {
            id: server
            objectName: "server"
            iconName: "link"
            placeholderText: qsTr("Сервер Jitsi")
            Accessible.name: placeholderText
            Layout.fillWidth: true
            onAccepted: name.forceActiveFocus()
        }
        RowLayout {
            ChromaticTextField {
                id: name
                objectName: "roomName"
                placeholderText: qsTr("Название без пробелов")
                maximumLength: 128
                Accessible.name: qsTr("Имя комнаты")
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                onAccepted: create.click()
            }
            IconButton {
                text: qsTr("Сгенерировать новое имя")
                iconName: "refresh"
                onClicked: name.text = root.book.backend.generate_name()
            }
        }
        Label {
            text: qsTr("Ссылка сохранится на этом компьютере. Комната откроется при первом входе.")
            color: "#c2c2c2"
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        ActionButton {
            id: create
            objectName: "createRoom"
            text: qsTr("Создать и сохранить")
            enabled: !!server.text.trim() && !!name.text.trim()
            Layout.fillWidth: true
            onClicked: {
                const link = root.book.backend.room_link(server.text, name.text)
                if (!link) {
                    root.session.warning(qsTr("Проверьте сервер и имя. Используйте буквы, цифры и дефисы."))
                    return
                }
                root.book.setSaved(link, true)
                root.choose(link)
            }
        }
        Label {
            text: qsTr("Сохранённые комнаты")
            font.pixelSize: 17
            font.weight: Font.DemiBold
            color: "white"
            Layout.topMargin: 8
        }
        ListView {
            model: root.book.links
            clip: true
            spacing: 4
            Layout.fillWidth: true
            Layout.fillHeight: true
            ScrollBar.vertical: ScrollBar {}
            Label {
                anchors.centerIn: parent
                visible: root.book.links.length === 0
                color: "#bcbcbc"
                text: qsTr("Сохраняйте встречи кнопкой со звездой")
            }
            delegate: RowLayout {
                id: row
                required property string modelData
                width: ListView.view.width - 10
                ItemDelegate {
                    id: savedRoom
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    onClicked: root.choose(row.modelData)
                    background: Rectangle { radius: Theme.radiusL; color: savedRoom.hovered || savedRoom.visualFocus ? "#383838" : "transparent" }
                    contentItem: Column {
                        spacing: 3
                        Label {
                            text: decodeURIComponent(row.modelData.slice(row.modelData.lastIndexOf("/") + 1))
                            font.weight: Font.DemiBold
                            color: "white"
                            textFormat: Text.PlainText
                            width: parent.width
                            elide: Text.ElideRight
                        }
                        Label {
                            text: row.modelData.slice(0, row.modelData.lastIndexOf("/"))
                            color: "#bcbcbc"
                            font.pixelSize: 13
                            width: parent.width
                            elide: Text.ElideMiddle
                            textFormat: Text.PlainText
                        }
                    }
                }
                LinkButtons { book: root.book; link: row.modelData; removable: true }
            }
        }
    }
}
