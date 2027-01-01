pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtTest
import "../qml"
import "../qml/components"

Item {
    id: root
    width: 350
    height: 510

    QtObject {
        id: stub
        property int sent: 0
        property string requested
        property var answer
        property bool imageAvailable: false
        property int uploads: 0
        function chat(text, stanza, actor, quote) { answer = [text, stanza, actor, quote] }
        function paste_image(ready) {
            if (imageAvailable && ready)
                update("image-draft", "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
            return imageAvailable
        }
        function finish_image(send) { if (send) ++uploads }
        function transfer_file(id, location) { requested = id + location }
        signal update(string kind, string data)
        function receive(target, emoji, who) {
            update("reaction", JSON.stringify({
                messageId: target, emoji: emoji, actor: who, name: "Оля", mine: who === "me"
            }))
        }
        function react(target, emoji) {
            ++sent
            receive(target, emoji, "me")
        }
    }
    Session { id: room; backend: stub }
    Component {
        id: chat
        Chat { anchors.fill: parent; session: room }
    }

    TestCase {
        name: "Chat"
        when: windowShown

        function init() {
            stub.sent = 0
            stub.uploads = 0
            stub.imageAvailable = false
            stub.answer = null
            for (const id of ["old", "new", ""])
                stub.update("message", JSON.stringify({messageId: id, name: "Оля", text: "Да", mine: false}))
        }

        function cleanup() {
            stub.update("end", "")
        }

        function test_quoteSelectionAndReply() {
            room.rename("peer:peer", "Личное имя")
            stub.update("message", JSON.stringify({messageId: "source", stanzaId: "stable", actor: "peer",
                name: "Оля", text: "Привет, мир", mine: false}))
            const view = createTemporaryObject(chat, root)
            waitForRendering(view)
            const input = findChild(view, "chatInput")
            input.text = "Ответ"
            const reply = findChild(view, "reply-source")
            const preview = findChild(view, "replyDraft")
            mouseClick(reply)
            compare(preview.text, "Оля · Привет, мир")
            waitForRendering(view)
            mouseClick(findChild(view, "cancelReply"))
            verify(!preview.visible)
            compare(input.text, "Ответ")
            const original = findChild(view, "message-source")
            original.forceActiveFocus()
            original.select(8, 11)
            mouseClick(reply)
            compare(preview.text, "Оля · мир")
            verify(input.activeFocus)
            keyClick(Qt.Key_Return)
            compare(stub.answer, ["Ответ", "stable", "peer", "Оля · мир"])
            verify(!preview.visible)
            compare(input.text, "")
            stub.update("message", JSON.stringify({messageId: "response", replyTo: "stable",
                name: "Я", text: "Ответ", mine: true}))
            tryVerify(() => !!findChild(view, "quote-response"))
            compare(findChild(view, "quote-response").text, "Оля · Привет, мир")
            stub.update("message", JSON.stringify({messageId: "other", quote: "<b>цитата</b>",
                name: "Оля", text: "ответ", mine: false}))
            tryVerify(() => !!findChild(view, "quote-other"))
            compare(findChild(view, "quote-other").textFormat, Text.PlainText)
        }

        function test_quoteLimitsAndReopen() {
            const quote = room.quoteText("Оля", "а\n" + "👋".repeat(300))
            compare(quote, "Оля · а " + "👋".repeat(232) + "...")
            const view = createTemporaryObject(chat, root)
            waitForRendering(view)
            mouseClick(findChild(view, "reply-new"))
            view.visible = false
            const detached = createTemporaryObject(chat, root, {detached: true})
            waitForRendering(detached)
            compare(findChild(detached, "replyDraft").text, "Оля · Да")
            stub.update("end", "")
            compare(room.chatReply, null)
        }

        function test_pasteRequiresConfirmationAndPreservesText() {
            const view = createTemporaryObject(chat, root)
            waitForRendering(view)
            const input = findChild(view, "chatInput")
            const preview = findChild(view, "imageDraft")
            const send = findChild(view, "sendImage")
            input.text = "Черновик"
            input.forceActiveFocus()
            stub.imageAvailable = true
            keyClick(Qt.Key_V, Qt.ControlModifier)
            verify(!preview.visible)
            stub.update("files-ready", "")
            keyClick(Qt.Key_V, Qt.ControlModifier)
            tryCompare(preview, "status", Image.Ready)
            compare(stub.uploads, 0)
            compare(input.text, "Черновик")
            waitForRendering(view)
            mouseClick(findChild(view, "cancelImage"))
            verify(!preview.visible)
            compare(stub.uploads, 0)
            keyClick(Qt.Key_V, Qt.ControlModifier)
            tryCompare(preview, "status", Image.Ready)
            stub.update("file-busy", "true")
            verify(!send.enabled)
            stub.update("file-busy", "false")
            waitForRendering(view)
            mouseClick(send)
            compare(stub.uploads, 1)
            verify(!preview.visible)
            compare(input.text, "Черновик")
            keyClick(Qt.Key_V, Qt.ControlModifier)
            tryCompare(preview, "status", Image.Ready)
            stub.update("end", "")
            compare(room.imageDraft, "")
            compare(stub.uploads, 1)
        }

        function test_attachments() {
            const view = createTemporaryObject(chat, root)
            const attach = findChild(view, "attach")
            verify(!!attach && !attach.visible)
            stub.update("files-ready", "")
            verify(attach.visible)
            const file = JSON.stringify({fileId: "first", fileSize: 1024, name: "Оля", text: "фото.png", mine: false})
            stub.update("message", file)
            stub.update("message", file)
            compare(room.messages.count, 4)
            waitForRendering(view)
            compare(room.messages.get(3).fileId, "first")
            tryVerify(() => !!findChild(view, "preview-first"))
            findChild(view, "preview-first").click()
            compare(stub.requested, "first")
            stub.update("file-busy", "true")
            verify(!attach.enabled)
            stub.update("file-busy", "false")
            stub.update("preview", JSON.stringify(["first", "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="]))
            tryCompare(findChild(view, "image-first"), "status", Image.Ready)
            stub.update("file-removed", "first")
            compare(room.previewImage, "")
            compare(room.messages.count, 3)
            stub.update("message", JSON.stringify({fileId: "doc", fileSize: 42, name: "Оля", text: "a.pdf", mine: false}))
            waitForRendering(view)
            tryVerify(() => !!findChild(view, "preview-doc"))
            verify(!findChild(view, "preview-doc").visible)
            verify(findChild(view, "download-doc").enabled)
            stub.update("end", "")
            verify(!attach.visible)
        }

        function test_linksAndCopy() {
            const link = "https://example.org/a?x=1&y=2"
            const plain = "Вот  " + link + " 😁\n<текст>"
            stub.update("message", JSON.stringify({
                messageId: "url", name: "Оля", text: plain, mine: false,
                formattedText: 'Вот  <a href="https://example.org/a?x=1&amp;y=2">https://example.org/a?x=1&amp;y=2</a> <font size="5">😁</font><br>&lt;текст&gt;'
            }))
            const view = createTemporaryObject(chat, root)
            waitForRendering(view)
            const body = findChild(view, "message-url")
            verify(!!body && body.readOnly && body.selectByMouse)
            let opened = ""
            view.openLink.connect(url => { opened = url })
            const point = body.positionToRectangle(8)
            mouseClick(body, point.x + 1, point.y + point.height / 2)
            compare(opened, link)
            body.forceActiveFocus()
            body.select(0, 3)
            keyClick(Qt.Key_C, Qt.ControlModifier)
            const input = findChild(view, "chatInput")
            input.forceActiveFocus()
            keyClick(Qt.Key_V, Qt.ControlModifier)
            compare(input.text, "Вот")
            input.clear()
            mouseClick(findChild(view, "copy-url"))
            input.paste()
            compare(input.text, plain)
        }

        function test_groupByMessageAndActor() {
            stub.receive("", "😂", "a")
            stub.receive("absent", "😂", "a")
            stub.receive("old", "😂", "a")
            stub.receive("old", "😂", "a")
            stub.receive("old", "😂", "b")
            stub.receive("old", "🔥", "b")
            compare(room.messages.count, 3)
            const list = room.messages.get(0).reactions
            compare(list.count, 2)
            compare(list.get(0).voters.count, 2)
            compare(list.get(1).voters.count, 1)
            compare(room.messages.get(1).reactions.count, 0)
            compare(room.messages.get(2).reactions.count, 0)
        }

        function test_pickAndAdd() {
            const view = createTemporaryObject(chat, root)
            waitForRendering(view)
            verify(!findChild(view, "react-").visible)
            const open = findChild(view, "react-new")
            mouseClick(open)
            const choice = findChild(root.Overlay.overlay, "choose-👍")
            verify(!!choice && choice.visible)
            mouseClick(choice)
            tryCompare(stub, "sent", 1)
            const badge = findChild(view, "badge-new-👍")
            verify(badge.mine)
            verify(badge.font.pixelSize >= 22 && badge.font.pixelSize < choice.font.pixelSize)
            compare(badge.count, 1)
            stub.receive("new", "👍", "other")
            tryCompare(badge, "count", 2)
            waitForRendering(view)
            mouseClick(badge)
            tryCompare(stub, "sent", 2)
            stub.receive("old", "❤️", "other")
            const heart = findChild(view, "badge-old-❤️")
            verify(!heart.mine)
            waitForRendering(view)
            mouseClick(heart)
            tryCompare(stub, "sent", 3)
            compare(heart.count, 2)
            verify(heart.mine)
            compare(room.messages.count, 3)
        }

        function test_replaceOnlyMyVotes() {
            const list = room.messages.get(0).reactions
            const setMine = emojis => stub.update("reaction", JSON.stringify({
                messageId: "old", actor: "me", name: "Я", mine: true, emojis
            }))
            stub.receive("old", "😁", "a")
            stub.receive("old", "🥛", "a")
            setMine(["😁", "🫪"])
            compare(list.count, 3)
            compare(list.get(0).voters.count, 2)
            setMine(["🫪"])
            verify(!list.get(0).mine)
            compare(list.get(0).voters.count, 1)
            verify(list.get(2).mine)
            setMine([])
            compare(list.count, 2)
            compare(list.get(0).voters.get(0).actor, "a")
            compare(list.get(1).emoji, "🥛")
        }

        function test_revealMyReactionAtBottom() {
            for (let i = 0; i < 12; ++i)
                stub.update("message", JSON.stringify({messageId: String(i), name: "Оля", text: "Да", mine: false}))
            const view = createTemporaryObject(chat, root)
            waitForRendering(view)
            const button = findChild(view, "react-11")
            const list = button.parent.parent.ListView.view
            tryVerify(() => list.atYEnd)
            const before = list.contentY
            stub.receive("11", "😁", "other")
            waitForRendering(view)
            compare(list.contentY, before)
            stub.react("11", "😁")
            const badge = findChild(view, "badge-11-😁")
            tryVerify(() => badge.mapToItem(list, 0, badge.height).y <= list.height + 0.5, 800)
            verify(list.contentY > before)
            const first = list.contentY
            stub.react("10", "🤡")
            waitForRendering(view)
            verify(Math.abs(list.contentY - first) <= 0.5)
        }
    }
}
