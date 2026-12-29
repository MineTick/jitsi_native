import QtQuick
import QtQuick.Controls.Basic
import QtTest

Item {
    id: root
    width: 800
    height: 600

    QtObject {
        id: stub
        signal update(string kind, string data)
        function stats() {}
        function audio_devices() {
            update("audio", JSON.stringify({input: "", output: "", inputs: [], outputs: [], sounds: true, chatSounds: true}))
        }
    }

    TestCase {
        property var win
        name: "WindowMotion"
        when: windowShown

        function init() {
            // noqa: LDR-2 - the lowercase application entry point is not an importable QML type
            const comp = Qt.createComponent(Qt.resolvedUrl("../qml/main.qml"))
            tryCompare(comp, "status", Component.Ready)
            verify(comp.status === Component.Ready, comp.errorString())
            win = comp.createObject(null, {backend: stub})
            verify(win !== null)
            comp.destroy()
        }

        function cleanup() {
            win.destroy()
        }

        function toast() {
            return findChild(win.contentItem.Overlay.overlay, "errorToast")
        }

        function test_leaveDuringEntry() {
            stub.update("joined", "demo")
            tryVerify(() => win.meetingProgress > 0)
            stub.update("end", "")
            tryCompare(win, "meetingProgress", 0)
            stub.update("joined", "second")
            tryCompare(win, "meetingProgress", 1)
            stub.update("end", "")
            tryCompare(win, "meetingProgress", 0)
            verify(!toast())
        }

        function test_errorsInCallAndAfterDisconnect() {
            stub.update("joined", "demo")
            tryCompare(win, "meetingProgress", 1)
            stub.update("warning", "Нет микрофона")
            stub.update("warning", "Нет микрофона")
            stub.update("camera-error", "Нет камеры")
            const first = toast()
            verify(!!first)
            tryCompare(first, "opacity", 1)
            compare(first.message, "Нет микрофона")
            findChild(first, "dismiss").click()
            tryVerify(() => toast()?.message === "Нет камеры")
            findChild(toast(), "dismiss").click()
            tryVerify(() => !toast())
            stub.update("end", "Сервер не отвечает")
            tryCompare(win, "meetingProgress", 0)
            compare(toast().message, "Сервер не отвечает")
            tryVerify(() => !toast(), 5000)
        }

        function test_missingLink() {
            const join = findChild(win.contentItem, "join")
            tryCompare(join, "visible", true)
            mouseClick(join)
            compare(toast().message, "Вставьте ссылку на встречу")
        }

        function test_audioErrorAboveDialog() {
            findChild(win.contentItem, "audioSettings").click()
            verify(!!toast())
            tryCompare(toast(), "opacity", 1)
            verify(toast().message.includes(Qt.platform.os === "osx" ? "macOS" : "PipeWire"))
            mouseClick(findChild(toast(), "dismiss"))
            tryVerify(() => !toast(), 1000)
            verify(findChild(win.contentItem.Overlay.overlay, "saveAudio").visible)
        }
    }
}
