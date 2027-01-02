pragma ComponentBehavior: Bound
import QtCore
import QtQuick
import "../qml"
import "../qml/components"

ClientWindow {
    id: root
    title: qsTr("Jitsi Native · Демо раскладки")
    width: 1080
    height: 660
    minimumWidth: 760
    minimumHeight: 540
    visible: true
    color: Theme.background

    Session {
        id: room
        book.storage: StandardPaths.writableLocation(StandardPaths.TempLocation) + "/jitsi-tiles-demo.ini"
        backend: QtObject {
            signal update(string kind, string data)
            function join() { update("joined", "Демо") }
            function leave() { Qt.quit() }
            function prepare_share(active) {}
            function share(active) { update("share", active ? "on" : "off") }
            function pause_screen(paused) { update("share", paused ? "paused" : "on") }
            function raise_hand(raised) { update("hand", String(raised)) }
            function chat(text) { update("message", JSON.stringify({text, mine: true, name: room.nickname})) }
            function paste_image() { return false }
            function devices() {}
            function stats() {}
            function copy_diagnostics() {}
            function rejoin() {}
            function quality() {}
            function mix() {}
            function receive_video() {}
            function share_rtt() {}
            function audio_devices() {
                const devices = [{id: "demo", name: "Демо"}]
                update("audio", JSON.stringify({inputs: devices, outputs: devices, input: "demo",
                                                output: "demo", sounds: false, chatSounds: false}))
            }
            function save_audio() { return "" }
            function restart_output() {}
        }
    }

    function addGuest() {
        const names = ["Аня", "Максим", "Мария", "Денис", "Кира", "Лев", "Ира", "Борис"]
        const i = room.people
        room.participant({key: "peer:" + i, name: names[i - 1] ?? qsTr("Гость %1").arg(i),
                          mic: i % 3 !== 0, camera: false})
    }

    Component.onCompleted: {
        room.join("", "Серпенс", "")
        room.status = qsTr("Демо")
        for (let i = 0; i < 4; ++i)
            addGuest()
    }

    component StepButton: ActionButton {
        implicitWidth: 34
        implicitHeight: 34
        horizontalPadding: 0
        font.pixelSize: 20
        autoRepeat: true
    }

    Meeting {
        anchors.fill: parent
        session: room
        headerActions: Row {
            spacing: Theme.spacingS
            StepButton {
                objectName: "removeTile"
                text: "\u2212"
                Accessible.name: qsTr("Убрать плитку")
                enabled: room.tiles.count > 1
                onClicked: {
                    const key = room.tiles.get(room.tiles.count - 1).key
                    if (key === "desktop")
                        room.backend.share(false)
                    else
                        room.remove(key)
                }
            }
            StatusLabel {
                anchors.verticalCenter: parent.verticalCenter
                message: String(room.tiles.count)
                Accessible.name: qsTr("Плиток %1").arg(room.tiles.count)
                font.features: ({ "tnum": 1 })
                horizontalAlignment: Text.AlignHCenter
                width: 38
                color: Theme.textPrimary
            }
            StepButton {
                objectName: "addTile"
                text: "+"
                Accessible.name: qsTr("Добавить плитку")
                onClicked: root.addGuest()
            }
        }
    }
}
