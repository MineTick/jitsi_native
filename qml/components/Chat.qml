pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls.Basic
import QtQuick.Dialogs as Dialogs
import QtCore

Rectangle {
    id: root
    required property var session
    property bool detached: false
    property alias draft: edit.text
    signal closed()
    signal moveChat()
    signal openLink(string url)
    radius: 14
    color: Theme.surface

    component Quote: Label {
        color: "#bdd5ff"
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        maximumLineCount: 2
        elide: Text.ElideRight
        padding: 8
        leftPadding: 12
        background: Rectangle {
            color: "#21293a"
            radius: 5
            Rectangle { width: 3; height: parent.height; radius: 2; color: "#72a2ed" }
        }
    }

    ReactionPicker {
        id: picker
        parent: root.Overlay.overlay
        backend: root.session.backend
        enabled: !root.session.reconnecting
        onEnabledChanged: if (!enabled) close()
    }
    Dialogs.FileDialog {
        id: upload
        parentWindow: root.Window.window
        title: qsTr("Отправить файл участникам встречи")
        acceptLabel: qsTr("Отправить")
        onAccepted: root.session.backend.transfer_file("", selectedFile.toString())
    }
    Dialogs.FileDialog {
        id: download
        property string fileId
        parentWindow: root.Window.window
        title: qsTr("Сохранить вложение")
        fileMode: Dialogs.FileDialog.SaveFile
        onAccepted: {
            if (root.session.fileIndex(fileId) >= 0)
                root.session.backend.transfer_file(fileId, selectedFile.toString())
        }
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 12
        RowLayout {
            Label {
                text: qsTr("Чат встречи")
                font.pixelSize: 17
                color: "white"
                Layout.fillWidth: true
            }
            IconButton {
                objectName: "moveChat"
                text: root.detached ? qsTr("Вернуть чат во встречу") : qsTr("Открыть чат в отдельном окне")
                iconName: "detach"
                iconSize: Theme.iconSizeS
                rotation: root.detached ? 180 : 0
                onClicked: {
                    picker.close()
                    root.moveChat()
                    edit.forceActiveFocus()
                }
            }
            IconButton {
                visible: !root.detached
                text: qsTr("Закрыть чат")
                iconName: "close"
                onClicked: root.closed()
            }
        }
        ListView {
            id: timeline
            spacing: 14
            clip: true
            model: root.session.messages
            Layout.fillWidth: true
            Layout.fillHeight: true
            onCountChanged: Qt.callLater(positionViewAtEnd)
            onMovementStarted: reveal.stop()
            Tween { id: reveal; target: timeline; property: "contentY"; duration: Theme.durationReveal }
            add: Transition {
                Tween { property: "opacity"; from: 0; to: 1; duration: Theme.durationReveal }
                Tween { property: "scale"; from: 0.97; to: 1; duration: Theme.durationReveal }
            }
            delegate: Column {
                id: row
                required property var model
                required property int index
                width: ListView.view.width
                spacing: 4
                Connections {
                    target: root.session.messages
                    function onMyReaction(index, emoji) {
                        if (row.index === index)
                            Qt.callLater(row.showReaction, emoji)
                    }
                }
                RowLayout {
                    width: parent.width
                    spacing: Theme.spacingS
                    Avatar { name: author.text; Layout.preferredWidth: 30; Layout.preferredHeight: 30 }
                    Label {
                        id: author
                        color: row.model.mine ? "#99bbf3" : "#eee"
                        text: root.session.displayName("peer:" + row.model.actor, row.model.name)
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                        font.weight: Font.DemiBold
                        Layout.fillWidth: true
                    }
                    IconButton {
                        objectName: "reply-" + row.model.messageId
                        enabled: !root.session.reconnecting
                        iconName: "arrow"
                        rotation: 180
                        iconSize: 18
                        iconColor: hovered ? "white" : "#aaa"
                        text: body.selectedText ? qsTr("Цитировать выделенное") : qsTr("Ответить")
                        Layout.preferredWidth: 30
                        Layout.preferredHeight: 30
                        onClicked: {
                            root.session.chatReply = {
                                stanza: row.model.stanzaId, actor: row.model.actor || "",
                                quote: root.session.quoteText(row.model.name, body.selectedText || row.model.text)
                            }
                            edit.forceActiveFocus()
                        }
                    }
                    IconButton {
                        objectName: "copy-" + row.model.messageId
                        iconName: copied.running ? "check" : "copy"
                        iconSize: 17
                        iconColor: copied.running ? "#1ec26a" : hovered ? "white" : "#aaa"
                        text: copied.running ? qsTr("Скопировано") : qsTr("Скопировать сообщение")
                        Layout.preferredWidth: 30
                        Layout.preferredHeight: 30
                        onClicked: {
                            body.selectAll()
                            body.copy()
                            body.deselect()
                            copied.restart()
                        }
                        Timer { id: copied; interval: 1200 }
                    }
                    IconButton {
                        objectName: "react-" + row.model.messageId
                        enabled: !root.session.reconnecting
                        visible: !!row.model.messageId
                        iconName: "react"
                        iconSize: 19
                        iconColor: hovered ? "white" : "#aaa"
                        text: qsTr("Добавить реакцию")
                        Layout.preferredWidth: 30
                        Layout.preferredHeight: 30
                        onClicked: picker.show(this, row.model.messageId, row.model.reactions)
                    }
                }
                Quote {
                    objectName: "quote-" + row.model.messageId
                    visible: !!row.model.quote
                    width: parent.width
                    text: row.model.quote || ""
                    TapHandler {
                        enabled: !!row.model.replyTo
                        onTapped: {
                            const index = root.session.stanzaIndex(row.model.replyTo)
                            if (index >= 0)
                                timeline.positionViewAtIndex(index, ListView.Center)
                            else
                                root.session.notice(qsTr("Исходного сообщения нет в истории"))
                        }
                    }
                    HoverHandler {
                        enabled: !!row.model.replyTo
                        cursorShape: Qt.PointingHandCursor
                    }
                }
                TextEdit {
                    id: body
                    objectName: "message-" + row.model.messageId
                    width: parent.width
                    color: "white"
                    readOnly: true
                    selectByMouse: true
                    selectByKeyboard: true
                    persistentSelection: true
                    selectionColor: "#325ca5"
                    selectedTextColor: "white"
                    text: row.model.formattedText
                        ? '<style>a {color: #99c7ff}</style><span style="white-space: pre-wrap">' + row.model.formattedText + '</span>'
                        : row.model.text
                    textFormat: row.model.formattedText ? TextEdit.RichText : TextEdit.PlainText
                    wrapMode: TextEdit.Wrap
                    Accessible.name: row.model.text
                    onLinkActivated: link => {
                        if (/^https?:\/\//i.test(link))
                            root.openLink(link)
                    }
                    HoverHandler { cursorShape: body.hoveredLink ? Qt.PointingHandCursor : Qt.IBeamCursor }
                }
                RowLayout {
                    visible: !!row.model.fileId
                    width: parent.width
                    enabled: root.session.filesReady && !root.session.fileBusy
                    Label {
                        color: "#bfc1d8"
                        text: Qt.locale().formattedDataSize(row.model.fileSize || 0)
                        Layout.fillWidth: true
                    }
                    IconButton {
                        objectName: "preview-" + row.model.fileId
                        visible: /\.(png|jpe?g|gif|webp)$/i.test(row.model.text)
                        iconName: "eye"
                        text: qsTr("Просмотреть изображение")
                        onClicked: root.session.backend.transfer_file(row.model.fileId, "")
                    }
                    ActionButton {
                        objectName: "download-" + row.model.fileId
                        text: qsTr("Скачать")
                        flat: true
                        onClicked: {
                            download.fileId = row.model.fileId
                            download.selectedFile = StandardPaths.writableLocation(StandardPaths.DownloadLocation)
                                + "/" + encodeURIComponent(row.model.text)
                            download.open()
                        }
                    }
                }
                Image {
                    id: preview
                    objectName: "image-" + row.model.fileId
                    width: parent.width
                    sourceSize: Qt.size(width * Screen.devicePixelRatio, 280 * Screen.devicePixelRatio)
                    height: visible ? Math.min(280, implicitHeight) : 0
                    visible: !!row.model.fileId && row.model.fileId === root.session.previewId
                    source: visible ? root.session.previewImage : ""
                    fillMode: Image.PreserveAspectFit
                    cache: false
                    asynchronous: true
                    onStatusChanged: if (status === Image.Ready)
                        Qt.callLater(row.showItem, preview)
                }
                Flow {
                    id: chips
                    enabled: !root.session.reconnecting
                    width: parent.width
                    spacing: 5
                    visible: badges.count > 0
                    Repeater {
                        id: badges
                        model: row.model.reactions
                        EmojiButton {
                            id: badge
                            required property var model
                            objectName: "badge-" + row.model.messageId + "-" + emoji
                            emoji: model.emoji
                            count: model.voters.count
                            mine: model.mine
                            onClicked: root.session.backend.react(row.model.messageId, emoji)
                            ToolTip {
                                visible: badge.hovered || badge.visualFocus
                                delay: 300
                                contentItem: Label {
                                    color: "white"
                                    textFormat: Text.PlainText
                                    wrapMode: Text.Wrap
                                    text: {
                                        const people = badge.model.voters
                                        let names = []
                                        for (let i = 0; i < people.count; ++i)
                                            names.push(root.session.displayName("peer:" + people.get(i).actor, people.get(i).name))
                                        return names.join(", ") + (badge.mine ? "\n" + qsTr("Нажмите, чтобы снять реакцию") : "")
                                    }
                                }
                                background: Rectangle { radius: Theme.radiusL; color: "#383838" }
                            }
                        }
                    }
                }
                function showReaction(emoji) {
                    chips.forceLayout()
                    for (let i = 0; i < badges.count; ++i) {
                        const item = badges.itemAt(i) as EmojiButton
                        if (item.emoji === emoji)
                            return showItem(item)
                    }
                }
                function showItem(item) {
                    row.forceLayout()
                    timeline.forceLayout()
                    const top = item.mapToItem(timeline, 0, 0).y
                    const delta = Math.min(0, top) + Math.max(0, top + item.height - timeline.height)
                    if (Math.abs(delta) > 0.5 && !timeline.dragging) {
                        timeline.cancelFlick()
                        reveal.to = timeline.contentY + delta
                        reveal.restart()
                    }
                }
            }
        }
        RowLayout {
            visible: !!root.session.chatReply
            Quote {
                objectName: "replyDraft"
                text: root.session.chatReply?.quote || ""
                Layout.fillWidth: true
            }
            IconButton {
                objectName: "cancelReply"
                text: qsTr("Отменить ответ")
                iconName: "close"
                onClicked: root.session.chatReply = null
            }
        }
        RowLayout {
            visible: !!root.session.imageDraft
            Image {
                id: imageDraft
                objectName: "imageDraft"
                sourceSize: Qt.size(width * Screen.devicePixelRatio, height * Screen.devicePixelRatio)
                source: root.session.imageDraft
                fillMode: Image.PreserveAspectFit
                cache: false
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(110, root.height * 0.2)
                Accessible.name: qsTr("Изображение из буфера обмена")
            }
            IconButton {
                objectName: "cancelImage"
                text: qsTr("Убрать изображение")
                iconName: "close"
                onClicked: root.finishImage(false)
            }
            IconButton {
                objectName: "sendImage"
                text: qsTr("Отправить изображение")
                iconName: "send"
                backgroundColor: enabled ? Theme.accentHover : Theme.controlHover
                enabled: imageDraft.status === Image.Ready && root.session.filesReady
                    && !root.session.fileBusy && !root.session.reconnecting
                onClicked: root.finishImage(true)
            }
        }
        RowLayout {
            IconButton {
                objectName: "attach"
                visible: root.session.filesReady
                enabled: !root.session.fileBusy
                iconName: "attach"
                text: qsTr("Прикрепить файл")
                onClicked: upload.open()
                BusyIndicator { anchors.fill: parent; running: root.session.fileBusy }
            }
            ChromaticTextField {
                id: edit
                objectName: "chatInput"
                placeholderText: root.session.reconnecting ? qsTr("Ждём подключения...") : qsTr("Сообщение")
                maximumLength: 3000
                Layout.fillWidth: true
                Keys.onPressed: event => {
                    if (event.matches(StandardKey.Paste))
                        event.accepted = root.session.backend.paste_image(root.session.filesReady
                            && !root.session.fileBusy && !root.session.reconnecting)
                }
                onAccepted: send()
                function send() {
                    if (!root.session.reconnecting && text.trim()) {
                        const reply = root.session.chatReply
                        root.session.backend.chat(text, reply?.stanza || "", reply?.actor || "", reply?.quote || "")
                        root.session.chatReply = null
                        clear()
                    }
                }
            }
            IconButton {
                text: qsTr("Отправить")
                enabled: !root.session.reconnecting && !!edit.text.trim()
                iconName: "send"
                onClicked: edit.send()
            }
        }
    }

    function finishImage(send) {
        root.session.imageDraft = ""
        root.session.backend.finish_image(send)
        edit.forceActiveFocus()
    }
}
