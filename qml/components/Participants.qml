pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls.Basic

Rectangle {
    id: root
    required property var session
    signal options(string key)
    signal closed()
    radius: 14
    color: Theme.surface

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 12
        spacing: 10
        RowLayout {
            Label {
                text: qsTr("Участники · %1").arg(root.session.people)
                font.pixelSize: 17
                font.weight: Font.DemiBold
                color: "white"
                Layout.fillWidth: true
            }
            IconButton {
                text: qsTr("Закрыть список")
                iconName: "close"
                onClicked: root.closed()
            }
        }
        ChromaticTextField {
            id: search
            placeholderText: qsTr("Найти участника")
            clearable: true
            Accessible.name: placeholderText
            Layout.fillWidth: true
            Layout.minimumWidth: 0
        }
        ListView {
            clip: true
            model: root.session.tiles
            Layout.fillWidth: true
            Layout.fillHeight: true
            ScrollBar.vertical: ScrollBar {}
            delegate: ItemDelegate {
                id: row
                required property var model
                readonly property bool local: model.key === "local"
                readonly property string title: root.session.displayName(model.key, model.name)
                readonly property bool match: !!model.member && (title + " " + model.name).toLowerCase().includes(search.text.trim().toLowerCase())
                width: ListView.view.width
                height: match ? 62 : 0
                visible: match
                enabled: !local
                padding: 6
                onClicked: root.options(model.key)
                background: Rectangle {
                    color: row.hovered || row.visualFocus ? Theme.backgroundTertiary : "transparent"
                    radius: 9
                    Behavior on color { Tween {} }
                }
                contentItem: RowLayout {
                    spacing: Theme.spacingS
                    Avatar { name: row.title; Layout.preferredWidth: 36; Layout.preferredHeight: 36 }
                    ColumnLayout {
                        spacing: 2
                        Layout.fillWidth: true
                        Label {
                            text: row.local ? qsTr("%1 (вы)").arg(row.title) : row.title
                            textFormat: Text.PlainText
                            elide: Text.ElideRight
                            color: "white"
                            font.weight: Font.DemiBold
                            Layout.fillWidth: true
                        }
                        Label {
                            text: (row.model.moderator ? qsTr("Модератор") : qsTr("Участник"))
                                + (row.local ? "" : row.model.solo ? qsTr(" · Соло") : root.session.soloCount ? qsTr(" · Без звука") : row.model.gain !== 100 ? " · " + row.model.gain + "%" : "")
                            color: row.model.moderator ? "#99bbf3" : "#bcbcbc"
                            font.pixelSize: 12
                        }
                    }
                    Glyph { name: "hand"; visible: row.model.hand; color: "#ffd600"; size: 17 }
                    Glyph { name: row.model.mic ? "mic" : "muted"; color: row.model.mic ? "#fff" : "#aaa"; size: 17 }
                    Glyph { name: row.model.camera ? "camera" : "hidden"; color: "#ccc"; size: 17 }
                    Glyph { name: "more"; opacity: row.local ? 0 : 1; size: 18 }
                }
            }
        }
        ActionButton {
            objectName: "muteAll"
            visible: root.session.moderator && root.session.people > 1
            text: qsTr("Выключить микрофоны всем")
            Layout.fillWidth: true
            onClicked: root.options("")
        }
    }
}
