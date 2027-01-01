pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml/components"

TestCase {
    id: root
    property string warning
    name: "Audio"
    width: 760
    height: 441
    when: windowShown
    QtObject {
        id: stub
        property string mic: ""
        property string speaker: ""
        property bool sounds: true
        property bool chatSounds: true
        property bool keepScreenOn: true
        property int saves: 0
        property int bitrate: 96000
        property bool stereo: false
        property bool red: false
        property bool echoCancel: false
        property bool noiseSuppression: false
        property bool autoMic: false
        property string failure
        signal update(string kind, string data)

        function audio_devices() {
            update("audio", JSON.stringify({
                input: mic, output: speaker, sounds, chatSounds,
                bitrate, stereo, red, echoCancel, noiseSuppression, autoMic,
                inputs: [{id: "usb-mic", name: "USB"}],
                outputs: [{id: "usb", name: "USB"}, {id: "bt", name: "Bluetooth"}]
            }))
        }
        function save_audio(devices, enabled, messages, rate, features) {
            if (failure)
                return failure
            ++saves
            mic = devices[0]
            speaker = devices[1]
            sounds = enabled
            chatSounds = messages
            bitrate = rate
            stereo = features.includes("stereo")
            red = features.includes("red")
            echoCancel = features.includes("echoCancel")
            noiseSuppression = features.includes("noiseSuppression")
            autoMic = features.includes("autoMic")
            return ""
        }
    }

    Component {
        id: panel
        AudioDialog { session: ({backend: stub, book: stub, joined: false, warning: message => root.warning = message}) }
    }

    Component {
        id: monitor
        AudioRoutes {
            id: watch
            property int restarts: 0
            property int losses: 0
            property bool micOn: true
            property string log
            devices: QtObject {
                property var defaultAudioInput: ({id: new Uint8Array([5, 6]).buffer})
                property var defaultAudioOutput: null
                property var audioInputs: [defaultAudioInput]
                property var audioOutputs: []
            }
            session: QtObject {
                property bool mic: watch.micOn
                function recordDiagnostic(now, line) { watch.log += line }
                function warning(message) {}
                property QtObject backend: QtObject {
                    signal update(string kind, string data)
                    function audio_devices() {
                        update("audio", JSON.stringify({input: "", output: "", inputs: [], outputs: []}))
                    }
                    function restart_output() { ++watch.restarts }
                    function input_lost() { ++watch.losses }
                }
            }
        }
    }

    function test_audioRoutes() {
        const watch = createTemporaryObject(monitor, root)
        compare(watch.routes.mic, "5.6")
        watch.devices.defaultAudioInput = {id: new ArrayBuffer(0)}
        watch.devices.audioInputs = []
        tryCompare(watch, "losses", 1)
        const selected = {input: "usb", output: "headset", inputs: [{id: "usb"}], outputs: [{id: "headset"}]}
        watch.updateRoutes(selected, "desktop", "speakers", [])
        watch.updateRoutes(selected, "another", "another", [])
        compare(watch.losses, 1)
        const unplugged = {input: selected.input, output: selected.output, inputs: [], outputs: []}
        watch.updateRoutes(unplugged, "desktop", "speakers", [])
        watch.updateRoutes(unplugged, "desktop", "speakers", [])
        compare(watch.losses, 2)
        tryCompare(watch, "restarts", 1)
        watch.micOn = false
        watch.updateRoutes(selected, "desktop", "speakers", [])
        watch.updateRoutes(unplugged, "desktop", "speakers", [])
        compare(watch.losses, 2)
        tryCompare(watch, "restarts", 2)
        verify(!watch.log.includes("usb") && !watch.log.includes("headset"))
    }

    function test_outputRetryLimit() {
        const watch = createTemporaryObject(monitor, root)
        for (let i = 1; i <= 3; ++i) {
            watch.session.backend.update("output-error", "private")
            watch.session.backend.update("output-error", "private")
            tryCompare(watch, "restarts", i)
        }
        watch.session.backend.update("output-error", "private")
        compare(watch.attempts, 3)
        verify(!watch.log.includes("private"))
    }

    function test_shortWindow() {
        const dialog = createTemporaryObject(panel, root, {session: {backend: stub, book: stub, joined: true}})
        verify(!!dialog, "Component exists")
        if (!Theme.reducedMotion)
            compare(dialog.y, dialog.parent.height)
        tryCompare(dialog, "opened", true)
        fuzzyCompare(dialog.y, (dialog.parent.height - dialog.height) / 2, 1)
        const save = findChild(dialog, "saveAudio")
        verify(!!save, "Object exists")
        compare(save.mapToItem(dialog.parent, 0, save.height).y <= dialog.parent.height, true)
        dialog.height = 320
        const viewport = dialog.contentItem
        tryVerify(() => viewport.contentHeight > viewport.height)
        const top = save.mapToItem(viewport, 0, 0).y
        verify(top >= viewport.height)
        viewport.contentY = viewport.contentHeight - viewport.height
        compare(save.mapToItem(viewport, 0, 0).y, top)
        verify(save.mapToItem(dialog.parent, 0, save.height).y <= dialog.parent.height)
    }

    function test_opusSettings() {
        const dialog = createTemporaryObject(panel, this)
        findChild(dialog, "audioProfile").click()
        const rate = findChild(dialog, "bitrate")
        compare(rate.currentValue, 96000)
        rate.currentIndex = 3
        findChild(dialog, "stereo").click()
        findChild(dialog, "opusRed").click()
        dialog.refresh()
        findChild(dialog, "saveAudio").click()
        compare(stub.bitrate, 192000)
        const next = createTemporaryObject(panel, this)
        verify(findChild(next, "stereo").checked)
        verify(findChild(next, "opusRed").checked)
        compare(findChild(next, "bitrate").currentValue, 192000)
    }

    function test_microphoneFilters() {
        const dialog = createTemporaryObject(panel, root)
        verify(!!dialog, "Component exists")
        dialog.sending = true
        const echo = findChild(dialog, "echoCancel")
        const noise = findChild(dialog, "noiseSuppression")
        const save = findChild(dialog, "saveAudio")
        verify(!!echo, "Object exists")
        verify(!!noise, "Object exists")
        verify(!!save, "Object exists")
        compare(echo.checked, false)
        compare(noise.checked, false)
        echo.click()
        dialog.refresh()
        save.click()
        compare(stub.echoCancel, true)
        compare(stub.noiseSuppression, false)
        const next = createTemporaryObject(panel, root)
        verify(!!next, "Component exists")
        next.sending = true
        const restored = findChild(next, "echoCancel")
        const other = findChild(next, "noiseSuppression")
        const apply = findChild(next, "saveAudio")
        verify(!!restored, "Object exists")
        verify(!!other, "Object exists")
        verify(!!apply, "Object exists")
        compare(restored.checked, true)
        restored.click()
        other.click()
        apply.click()
        compare(stub.echoCancel, false)
        compare(stub.noiseSuppression, true)
    }

    function test_autoMicOptIn() {
        const dialog = createTemporaryObject(panel, root)
        const toggle = findChild(dialog, "autoMic")
        verify(!toggle.checked)
        toggle.click()
        findChild(dialog, "saveAudio").click()
        verify(stub.autoMic)
        const restored = createTemporaryObject(panel, root)
        verify(findChild(restored, "autoMic").checked)
    }

    function test_failedSave() {
        const dialog = createTemporaryObject(panel, this)
        stub.failure = "Не удалось записать настройки"
        findChild(dialog, "keepScreenOn").click()
        findChild(dialog, "saveAudio").click()
        verify(stub.keepScreenOn)
        compare(root.warning, stub.failure)
        stub.failure = ""
        verify(dialog.visible)
    }

    function test_selectAndRestore() {
        stub.mic = "usb-mic"
        stub.speaker = ""
        const dialog = createTemporaryObject(panel, this)
        const mic = findChild(dialog, "audioInput")
        const speaker = findChild(dialog, "audioOutput")
        compare(mic.currentValue, "usb-mic")
        compare(speaker.currentValue, "")
        const sounds = findChild(dialog, "entrySounds")
        const messages = findChild(dialog, "chatSounds")
        verify(!!messages && messages.checked)
        verify(sounds.checked)
        sounds.click()
        speaker.currentIndex = 2
        dialog.refresh()
        verify(!sounds.checked)
        compare(speaker.currentValue, "bt")
        findChild(dialog, "saveAudio").click()
        compare(stub.speaker, "bt")
        compare(stub.mic, "usb-mic")
        const next = createTemporaryObject(panel, this)
        verify(!findChild(next, "entrySounds").checked)
        verify(findChild(next, "chatSounds").checked)
        findChild(next, "chatSounds").click()
        compare(findChild(next, "audioOutput").currentValue, "bt")
        findChild(next, "audioInput").currentIndex = 0
        findChild(next, "saveAudio").click()
        compare(stub.mic, "")
        verify(!stub.chatSounds)
        compare(stub.speaker, "bt")
    }

    function test_disconnectedAndCancel() {
        stub.speaker = "disconnected"
        const before = stub.saves
        const dialog = createTemporaryObject(panel, this)
        const speaker = findChild(dialog, "audioOutput")
        compare(speaker.currentValue, "disconnected")
        verify(speaker.currentText.includes("Недоступно"))
        speaker.currentIndex = 0
        findChild(dialog, "keepScreenOn").click()
        dialog.reject()
        verify(stub.keepScreenOn)
        compare(stub.saves, before)
        compare(stub.speaker, "disconnected")
    }
}
