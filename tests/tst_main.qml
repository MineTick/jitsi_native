import QtQuick
import QtQuick.Controls.Basic
import QtTest

Item {
    id: root
    width: 800
    height: 600

    Component {
        id: devices
        QtObject {
            property var defaultAudioInput: null
            property var defaultAudioOutput: null
            property var audioInputs: []
            property var audioOutputs: []
        }
    }

    QtObject {
        id: stub
        property bool inhibit_display
        property int restarts: 0
        function restart_output() { ++restarts }
        property string copied
        property string saved
        function save_diagnostics(path, text) {
            saved = text
            return path.endsWith(".txt")
        }
        function copy_diagnostics(text) { copied = text }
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
            stub.saved = ""
            // noqa: LDR-2 - the lowercase application entry point is not an importable QML type
            const comp = Qt.createComponent(Qt.resolvedUrl("../qml/main.qml"))
            tryCompare(comp, "status", Component.Ready)
            verify(comp.status === Component.Ready, comp.errorString())
            win = comp.createObject(null, {backend: stub, audioDevices: devices})
            verify(win !== null)
            comp.destroy()
        }

        function cleanup() {
            win.destroy()
        }

        function toast() {
            return findChild(win.contentItem.Overlay.overlay, "errorToast")
        }

        function test_copyAfterLeaving() {
            const copy = findChild(win.contentItem, "copyLastDiagnostics")
            const save = findChild(win.contentItem, "saveLastDiagnostics")
            verify(!!copy && !copy.visible)
            verify(!!save && !save.visible)
            stub.update("joined", "demo")
            tryCompare(win, "meetingProgress", 1)
            const tools = findChild(win.contentItem, "meetingTools")
            verify(!!tools)
            compare(stub.inhibit_display, tools.session.book.keepScreenOn)
            stub.update("status", "В комнате")
            stub.update("end", "")
            verify(!stub.inhibit_display)
            tryCompare(win, "meetingProgress", 0)
            verify(copy.visible && copy.enabled)
            verify(save.visible && save.enabled)
            const dialog = findChild(win, "diagnosticsFile")
            verify(!!dialog && !dialog.visible)
            compare(dialog.snapshot, "")
            verify(!toast())
            waitForRendering(copy)
            mouseClick(copy)
            verify(stub.copied.includes("В комнате"))
            verify(!stub.copied.includes("demo"))
            tryVerify(() => !!toast())
            compare(toast().message, "Лог связи скопирован")
        }

        function test_saveDiagnostics_data() {
            return [{tag: "meeting", leave: false}, {tag: "lobby", leave: true}]
        }

        function test_saveDiagnostics(data) {
            const picker = {
                visible: false,
                opens: 0,
                open() {
                    ++picker.opens
                    picker.visible = true
                }
            }
            compare(win.logFile, findChild(win, "diagnosticsFile"))
            win.logFile = picker
            stub.update("joined", "demo")
            tryCompare(win, "meetingProgress", 1)
            const tools = findChild(win.contentItem, "meetingTools")
            const session = tools.session
            stub.update("status", "В комнате")
            let save
            if (data.leave) {
                stub.update("end", "")
                tryCompare(win, "meetingProgress", 0)
                save = findChild(win.contentItem, "saveLastDiagnostics")
            } else {
                tools.click()
                save = findChild(tools, "saveDiagnostics")
            }
            tryVerify(() => save.visible && save.enabled)
            const snapshot = session.diagnosticText()
            compare(picker.opens, 0)
            save.click()
            compare(picker.opens, 1)
            compare(picker.snapshot, snapshot)
            verify(picker.selectedFile.toString().endsWith(".txt"))

            picker.selectedFile = "file:///tmp/selected.txt"
            session.diagnostics = session.diagnostics.concat("new line")
            save.click()
            compare(picker.opens, 1)
            compare(picker.snapshot, snapshot)
            compare(picker.selectedFile, "file:///tmp/selected.txt")
        }

        function test_diagnosticsDialogResult() {
            const dialog = findChild(win, "diagnosticsFile")
            verify(!!dialog && !dialog.visible)
            dialog.snapshot = "cancelled"
            dialog.rejected()
            compare(dialog.snapshot, "")
            compare(stub.saved, "")
            verify(!toast())
            dialog.snapshot = "snapshot"
            dialog.selectedFile = "file:///tmp/jitsi-test.txt"
            dialog.accepted()
            compare(stub.saved, "snapshot")
            compare(dialog.snapshot, "")
            tryVerify(() => !!toast())
            compare(toast().message, "Лог связи сохранён")
        }

        function test_audioRetryStopsOnLeave() {
            stub.update("joined", "demo")
            tryCompare(win, "meetingProgress", 1)
            const session = findChild(win.contentItem, "meetingTools").session
            stub.update("output-error", "private-speaker")
            verify(toast().message.includes("private-speaker"))
            tryCompare(stub, "restarts", 1)
            stub.update("input-error", "private-mic")
            const log = session.diagnosticText()
            verify(log.includes("audio output-error") && log.includes("audio input-error"))
            verify(log.includes("audio restart-output attempt=1"))
            verify(!log.includes("private"))
            stub.update("output-error", "private-speaker")
            stub.update("end", "")
            tryCompare(win, "meetingProgress", 0)
            wait(800)
            compare(stub.restarts, 1)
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
