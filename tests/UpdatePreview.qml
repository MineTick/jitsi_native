pragma ComponentBehavior: Bound
import QtQuick
import "../qml"
import "../qml/components"

ClientWindow {
    id: root
    width: 1080
    height: 660
    minimumWidth: 760
    minimumHeight: 540
    visible: true
    color: "#040404"
    title: qsTr("Jitsi Native · Демо обновления")
    Component.onCompleted: {
        Qt.application.version = "0.3.0"
        lobby.updates.preferences.checkUpdates = true
    }
    JoinView {
        id: lobby
        objectName: "updateLobby"
        anchors.fill: parent
        session: UpdateSession {
            id: fake
            onLastNoticeChanged: notices.show(lastNotice, "check")
        }
    }
    Timer {
        interval: lobby.updates.downloading ? 150 : 1200
        running: !!lobby.updates.action
        repeat: true
        onTriggered: {
            const updates = lobby.updates
            if (updates.downloading && updates.received < updates.bytes)
                fake.backend.update("update-progress", String(updates.received + updates.bytes / 20))
            else if (updates.installing)
                fake.backend.update("updates", JSON.stringify({installed: true}))
            else
                fake.backend.offer(updates.downloading, "0.3.1-dev.25")
        }
    }
    ErrorToasts {
        id: notices
        width: parent.width - 40
        anchors {
            horizontalCenter: parent.horizontalCenter
            bottom: parent.bottom
            bottomMargin: 20
        }
    }
    onClosing: event => event.accepted = !lobby.updates.waitOnExit()
}
