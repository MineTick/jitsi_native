import QtQuick

QtObject {
    id: root
    property bool busy
    property bool quitting
    property bool mic
    property bool camera
    property bool joined
    property string status
    property var diagnostics: []
    property string lastNotice
    function notice(message) { lastNotice = message }
    function warning(message) { lastNotice = message }
    function join() { notice("Демо обновлений работает без подключения к встречам") }
    function devices() { notice("В демо микрофон и камера отключены") }
    property QtObject book: QtObject {
        readonly property var backend: root.backend
        property bool keepScreenOn: true
        property string lastName
        property var links: []
        function clean() { return "" }
        function displayName() { return "" }
        function remember() {}
        function account() { return "" }
        function setSaved() {}
        property QtObject settings: QtObject {
            property bool checkUpdates: false
            property bool downloadUpdates: false
            property bool installUpdatesOnExit: false
        }
    }
    property var backend: QtObject {
        property string lastAction
        property int count
        signal update(string kind, string data)
        function generate_name() { return "demo" }
        function room_link(server, name) { return server + "/" + name }
        function audio_devices() {
            const devices = [{id: "", name: "Демо"}]
            update("audio", JSON.stringify({inputs: devices, outputs: devices, input: "", output: ""}))
        }
        function save_audio() { return "" }
        function updates_supported() { return true }
        function request_update(action) {
            lastAction = action
            ++count
            return true
        }
        function offer(ready, version = "0.4.0") {
            update("updates", JSON.stringify({version, size: 12500000, ready}))
        }
    }
}
