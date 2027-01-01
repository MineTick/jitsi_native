pragma ComponentBehavior: Bound
import QtCore
import QtQuick
import QtTest
import "../qml"
import "../qml/components"

TestCase {
    id: root
    name: "KeepScreenOn"
    width: 760
    height: 540
    when: windowShown
    readonly property url path: StandardPaths.writableLocation(StandardPaths.TempLocation)
        + "/jitsi-display-" + Date.now() + ".ini"

    QtObject {
        id: stub
        signal update(string kind, string data)
        function join() {}
        function audio_devices() {
            update("audio", JSON.stringify({
                input: "", output: "", inputs: [], outputs: [{id: "a", name: "USB"}],
                sounds: true, chatSounds: true
            }))
        }
        function save_audio() { return "" }
    }
    property var changes: []
    Component {
        id: session
        Session {
            backend: stub
            book.storage: root.path
            onInhibitDisplayChanged: root.changes.push(inhibitDisplay)
        }
    }
    Component { id: panel; AudioDialog {} }

    function test_callLifecycle() {
        const room = createTemporaryObject(session, root)
        verify(!!room)
        room.join("https://meet.example/demo", "Аня", "")
        stub.update("status", "Вход в комнату...")
        compare(changes, [])
        stub.update("joined", "demo")
        compare(changes, [true])
        stub.update("reconnecting", '[1,"xmpp-transport"]')
        stub.update("rejoined", "[]")
        compare(changes, [true])

        const dialog = createTemporaryObject(panel, root, {session: room})
        verify(!!dialog)
        const toggle = findChild(dialog, "keepScreenOn")
        verify(!!toggle && toggle.checked)
        toggle.click()
        compare(changes, [true])
        const save = findChild(dialog, "saveAudio")
        verify(!!save)
        save.click()
        compare(changes, [true, false])
        stub.update("end", "")
        dialog.destroy()
        room.destroy()
        tryVerify(() => !root.children.includes(room))

        const next = createTemporaryObject(session, root)
        verify(!!next)
        stub.update("joined", "other")
        compare(changes, [true, false])
        const again = createTemporaryObject(panel, root, {session: next})
        verify(!!again)
        const restored = findChild(again, "keepScreenOn")
        verify(!!restored && !restored.checked)
        restored.click()
        const apply = findChild(again, "saveAudio")
        verify(!!apply)
        apply.click()
        stub.update("end", "Нет связи")
        compare(changes, [true, false, true, false])
    }
}
