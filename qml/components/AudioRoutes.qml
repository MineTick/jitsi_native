pragma ComponentBehavior: Bound
import QtQuick

Item {
    id: root
    required property var session
    required property var devices
    property var routes: null
    property int attempts: 0

    function deviceKey(device) {
        if (!device?.id?.byteLength)
            return ""
        return Array.from(new Uint8Array(device.id)).join(".")
    }

    function updateRoutes(list, mic, speaker, inputs) {
        const previous = routes
        const pinnedMic = list.inputs.some(d => d.id === list.input)
        const pinnedOutput = list.outputs.some(d => d.id === list.output)
        routes = {input: list.input, output: list.output, pinnedMic, pinnedOutput, mic, speaker}
        if (!previous)
            return

        const lost = previous.pinnedMic ? !pinnedMic
            : previous.mic && previous.mic !== mic && !inputs.includes(previous.mic)
        if (previous.input === list.input && lost && session.mic) {
            session.recordDiagnostic(Date.now(), "audio input-lost")
            session.backend.input_lost()
        }
        if (previous.output === list.output && (previous.pinnedOutput !== pinnedOutput
                || (!pinnedOutput && previous.speaker !== speaker))) {
            attempts = 0
            retry.restart()
        }
    }

    Component.onCompleted: session.backend.audio_devices()
    Connections {
        target: root.devices
        function onAudioInputsChanged() { refresh.restart() }
        function onAudioOutputsChanged() { refresh.restart() }
    }
    Timer {
        id: refresh
        interval: 50
        onTriggered: root.session.backend.audio_devices()
    }
    Timer {
        id: retry
        interval: 350 * (1 << root.attempts)
        onTriggered: {
            ++root.attempts
            root.session.recordDiagnostic(Date.now(), "audio restart-output attempt=" + root.attempts)
            root.session.backend.restart_output()
            stable.restart()
        }
    }
    Timer {
        id: stable
        interval: 10000
        onTriggered: root.attempts = 0
    }
    Connections {
        target: root.session.backend
        function onUpdate(kind, data) {
            if (kind === "audio" && root.devices) {
                root.updateRoutes(JSON.parse(data), root.deviceKey(root.devices.defaultAudioInput),
                    root.deviceKey(root.devices.defaultAudioOutput), Array.from(root.devices.audioInputs).map(root.deviceKey))
            } else if (kind === "output-error" && !retry.running && root.attempts < 3)
                retry.start()
        }
    }
}
