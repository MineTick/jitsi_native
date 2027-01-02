pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs as Dialogs
import QtQuick.Layouts
import "components"

Item {
    id: root
    required property var session
    property int unread
    property string pinned
    property string pipKey
    property bool chatOpen: false
    property bool chatDetached: false
    property string chatDraft
    property bool peopleOpen: false
    property bool showingPeople: false
    property real peopleProgress: showingPeople ? 1 : 0
    Theme.SmoothToggle on peopleProgress { enabled: root.chatProgress > 0 && !root.chatDetached }
    property real chatProgress: chatOpen || peopleOpen ? 1 : 0
    Theme.SmoothToggle on chatProgress {}
    onChatOpenChanged: if (chatOpen) {
        showingPeople = false
        peopleOpen = false
        chatDetached = false
        unread = 0
    }
    onChatDetachedChanged: if (chatDetached)
        chatOpen = false
    onPeopleOpenChanged: if (peopleOpen) {
        showingPeople = true
        chatOpen = false
    }

    function manage(key: string) {
        actions.key = key
        actions.active = true
    }

    Dialogs.MessageDialog {
        id: confirmShare
        objectName: "confirmShare"
        title: qsTr("Показ экрана")
        text: qsTr("Показать всем участникам весь основной экран, включая уведомления?")
        buttons: Dialogs.MessageDialog.Yes | Dialogs.MessageDialog.No
        onVisibleChanged: if (visible) root.session.backend.prepare_share(true)
        onRejected: root.session.backend.prepare_share(false)
        onAccepted: {
            if (root.session.joined && !root.session.reconnecting && root.session.sharing === "off")
                root.session.backend.share(true)
            else
                root.session.backend.prepare_share(false)
        }
    }

    ClientWindow {
        id: chatWindow
        objectName: "chatWindow"
        transientParent: null
        title: (root.unread ? "(" + root.unread + ") " : "") + qsTr("Чат встречи · Jitsi Native")
        color: themeSurface
        width: 440
        height: 640
        minimumWidth: 400
        minimumHeight: 360
        visible: root.chatDetached && root.session.joined
        onActiveChanged: if (active) root.unread = 0
        onClosing: root.chatDetached = false
    }

    ScreenPip {
        id: pip
        readonly property int index: root.pipKey ? root.session.find(root.pipKey) : -1
        readonly property var tile: index >= 0 ? root.session.tiles.get(index) : null
        title: qsTr("Экран · %1").arg(root.session.displayName(root.pipKey, tile?.name ?? ""))
        frame: tile?.frame ?? ""
        visible: index >= 0 && tile?.limit !== 0
        onClosing: root.pipKey = ""
    }
    Loader {
        id: actions
        property string key
        active: false
        sourceComponent: MemberDialog {
            objectName: "actions"
            session: root.session
            memberKey: actions.key
            pinned: root.pinned === memberKey
            onPin: root.pinned = pinned ? "" : memberKey
            onClosed: actions.active = false
        }
    }

    component Banner: StatusLabel {
        visible: opacity > 0
        Layout.preferredHeight: implicitHeight * opacity
        Layout.topMargin: -column.spacing * (1 - opacity)
    }

    Connections {
        target: root.session
        function onJoinedChanged() {
            if (!root.session.joined) {
                root.chatDraft = ""
                root.chatDetached = false
                root.chatOpen = false
                root.unread = 0
            }
        }
        function onIncomingMessage() {
            root.session.backend.chat_sound()
            if (root.chatOpen || (root.chatDetached && chatWindow.active && chatWindow.visibility !== Window.Minimized))
                return
            ++root.unread
        }
    }

    Label {
        objectName: "roomTitle"
        visible: revealRoom.pressed && root.Window.active && root.session.joined
        text: visible ? root.session.room : ""
        textFormat: Text.PlainText
        x: 20
        y: 68
        z: 2
        width: Math.min(implicitWidth, root.width - 40)
        wrapMode: Text.WrapAnywhere
        padding: 14
        font.pixelSize: 18
        color: "white"
        background: Rectangle { radius: 12; color: "#222"; border.color: "#525252" }
    }

    ColumnLayout {
        id: column
        anchors.fill: parent
        anchors.margins: 20
        spacing: 16

        RowLayout {
            spacing: Theme.spacingM
            Layout.fillWidth: true
            IconButton {
                id: revealRoom
                objectName: "revealRoom"
                iconName: "eye"
                iconColor: pressed ? "#99bbf3" : "#c2c2c2"
                text: pressed ? "" : qsTr("Удерживайте, чтобы показать название комнаты")
                Accessible.name: qsTr("Показать название комнаты")
            }
            Label {
                text: qsTr("Встреча")
                textFormat: Text.PlainText
                elide: Text.ElideRight
                font.pixelSize: 20
                font.weight: Font.DemiBold
                color: "white"
                Layout.fillWidth: true
            }
            Label {
                id: duration
                property double now
                readonly property double start: root.session.meetingStartedAt || root.session.joinedAt
                readonly property int seconds: start ? Math.max(0, Math.floor((now - start) / 1000)) : 0
                readonly property string clock: (seconds >= 3600 ? Math.floor(seconds / 3600) + ":" : "")
                    + String(Math.floor(seconds / 60) % 60).padStart(2, "0") + ":" + String(seconds % 60).padStart(2, "0")
                objectName: "meetingDuration"
                visible: root.session.joined
                text: root.session.meetingStartedAt ? clock : qsTr("%1 с входа").arg(clock)
                color: "#e5e5e5"
                padding: 5
                leftPadding: 10
                rightPadding: 10
                font.features: ({ "tnum": 1 })
                background: Rectangle { radius: Theme.radiusL; color: Theme.backgroundTertiary }
                Accessible.name: qsTr("Длительность встречи · %1").arg(text)
                Timer {
                    interval: 1000
                    repeat: true
                    running: root.session.joined
                    triggeredOnStart: true
                    onTriggered: duration.now = Date.now()
                }
            }
            LinkButtons {
                book: root.session.book
                link: root.session.invitation
                nickname: root.session.nickname
                meetingCode: root.session.meetingCode
            }
            MeetingTools { session: root.session }
            StatusLabel {
                message: root.session.status
                color: "#bebfd5"
                elide: Text.ElideRight
                Layout.maximumWidth: Math.min(root.width * 0.38, Math.max(100, root.width - 610))
            }
            ActionButton {
                objectName: "people"
                flat: !root.peopleOpen
                text: String(root.session.people)
                icon { source: "icons/people.svg"; color: "white"; width: 21; height: 21 }
                Accessible.name: qsTr("Участники · %1").arg(text)
                ToolTip.visible: hovered
                ToolTip.text: qsTr("Участники")
                onClicked: root.peopleOpen = !root.peopleOpen
            }
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true
            GridView {
                id: grid
                readonly property int gap: 10
                readonly property int columns: Math.max(1, Math.ceil(Math.sqrt(root.session.tiles.count)))
                readonly property int rows: Math.max(1, Math.ceil(root.session.tiles.count / columns))
                width: parent.width + gap - (sidebar.width + 16) * root.chatProgress
                height: parent.height + gap
                interactive: false
                clip: true
                cellWidth: Math.floor(width / columns)
                cellHeight: Math.floor(height / rows)
                model: root.session.tiles
                onCountChanged: {
                    if (root.pinned && root.session.find(root.pinned) < 0)
                        root.pinned = ""
                    if (root.pipKey && root.session.find(root.pipKey) < 0)
                        root.pipKey = ""
                }
                add: Transition {
                    Theme.Smooth { property: "opacity"; from: 0; to: 1 }
                    Tween { property: "scale"; from: 0.96; to: 1; duration: Theme.durationReveal }
                }
                remove: Transition {
                    Tween { property: "opacity"; to: 0; duration: Theme.durationDismiss }
                    Tween { property: "scale"; to: 0.96; duration: Theme.durationDismiss }
                }
                delegate: Item {
                    id: cell
                    required property int index
                    required property var model
                    readonly property bool expanded: root.pinned === model.key
                    readonly property bool shown: !root.pinned || expanded
                    readonly property bool fresh: model.networkTime > 0 && duration.now - model.networkTime < 15000
                    // Keep the last slot while the removed tile fades
                    property rect slot
                    Binding on slot {
                        when: cell.index >= 0
                        restoreMode: Binding.RestoreNone
                        value: cell.expanded ? Qt.rect(0, 0, 1, 1)
                            : Qt.rect((cell.index % grid.columns) / grid.columns,
                                      Math.floor(cell.index / grid.columns) / grid.rows,
                                      1 / grid.columns, 1 / grid.rows)
                    }
                    width: grid.cellWidth
                    height: grid.cellHeight
                    z: expanded ? 2 : slot.width > 1 / grid.columns ? 1 : 0
                    Behavior on slot { Tween { duration: Theme.durationReveal } }
                    Tile {
                        objectName: "tile-" + cell.model.key
                        x: Math.round(cell.slot.x * grid.width) - cell.x
                        y: Math.round(cell.slot.y * grid.height) - cell.y
                        width: Math.round(cell.slot.width * grid.width) - grid.gap
                        height: Math.round(cell.slot.height * grid.height) - grid.gap
                        enabled: cell.shown && cell.index >= 0
                        opacity: cell.shown ? 1 : 0
                        visible: opacity > 0
                        Behavior on opacity { Tween {} }
                        frame: visible ? cell.model.frame ?? "" : ""
                        session: root.session
                        streamKey: cell.model.key
                        paused: cell.model.limit === 0
                        name: root.session.displayName(streamKey, cell.model.name)
                        screen: cell.model.screen
                        hand: cell.model.hand
                        member: cell.model.member
                        moderator: cell.model.moderator
                        muted: member && !cell.model.mic
                        level: member && !muted ? cell.model.level : 0
                        local: cell.model.key === "local"
                        network {
                            rtt: cell.model.rttTime > 0 && duration.now - cell.model.rttTime < 15000 ? cell.model.rtt : -1
                            loss: cell.fresh ? cell.model.loss : -1
                            jitter: cell.fresh ? cell.model.jitter : -1
                        }
                        poppedOut: root.pipKey === cell.model.key
                        onOptions: root.manage(cell.model.key)
                        onPopOut: root.pipKey = poppedOut ? "" : cell.model.key
                        onClicked: root.pinned = cell.expanded ? "" : cell.model.key
                    }
                }
            }
            Rectangle {
                id: sidebar
                radius: 14
                color: Theme.surface
                enabled: root.chatOpen || root.peopleOpen
                width: Math.min(354, root.width * 0.4)
                height: parent.height
                x: parent.width - width + (width + 20) * (1 - root.chatProgress)
                opacity: root.chatProgress
                Loader {
                    anchors.fill: parent
                    active: (root.showingPeople || root.peopleProgress > 0) && root.chatProgress > 0
                    enabled: root.peopleOpen
                    opacity: Math.max(0, 2 * root.peopleProgress - 1)
                    transform: Translate { x: 16 * (1 - root.peopleProgress) }
                    sourceComponent: Participants {
                        session: root.session
                        onOptions: key => root.manage(key)
                        onClosed: root.peopleOpen = false
                    }
                }
                Loader {
                    parent: root.chatDetached ? chatWindow.contentItem : sidebar
                    anchors.fill: parent
                    active: root.chatDetached || ((!root.showingPeople || root.peopleProgress < 1)
                        && (root.chatOpen || root.chatProgress > 0))
                    enabled: root.chatDetached || root.chatOpen
                    opacity: root.chatDetached ? 1 : Math.max(0, 1 - 2 * root.peopleProgress)
                    transform: Translate { x: root.chatDetached ? 0 : -16 * root.peopleProgress }
                    sourceComponent: Chat {
                        detached: root.chatDetached
                        draft: root.chatDraft
                        session: root.session
                        onDraftChanged: root.chatDraft = draft
                        onClosed: root.chatOpen = false
                        onOpenLink: url => {
                            if (!Qt.openUrlExternally(url))
                                root.session.warning(qsTr("Не удалось открыть ссылку"))
                        }
                        onMoveChat: {
                            if (detached)
                                root.chatOpen = true
                            else
                                root.chatDetached = true
                        }
                    }
                }
            }
        }

        Row {
            spacing: Theme.spacingM
            Layout.alignment: Qt.AlignHCenter
            DeviceControls { session: root.session }
            IconButton {
                objectName: "shareScreen"
                readonly property bool active: root.session.sharing !== "off"
                enabled: active || !root.session.reconnecting
                iconName: "screen"
                backgroundColor: active ? Theme.accentHover : hovered ? Theme.controlHover : Theme.backgroundTertiary
                text: active ? qsTr("Остановить показ экрана")
                    : Qt.platform.os === "osx" ? qsTr("Показать основной экран") : qsTr("Показать экран или окно")
                onClicked: {
                    if (!active && Qt.platform.os === "osx")
                        confirmShare.open()
                    else
                        root.session.backend.share(!active)
                }
            }
            IconButton {
                objectName: "pauseScreen"
                readonly property bool paused: root.session.sharing === "paused"
                visible: paused || root.session.sharing === "on"
                iconName: paused ? "play" : "pause"
                iconColor: paused ? Theme.background : "white"
                backgroundColor: paused ? "#ffd600" : hovered ? Theme.controlHover : Theme.backgroundTertiary
                text: paused ? qsTr("Продолжить показ экрана\nНа паузе участники видят последний кадр")
                             : qsTr("Приостановить показ экрана")
                onClicked: root.session.backend.pause_screen(!paused)
            }
            ScreenQuality { session: root.session }
            IconButton {
                objectName: "hand"
                enabled: !root.session.reconnecting
                iconName: "hand"
                iconColor: root.session.hand ? Theme.background : "white"
                backgroundColor: root.session.hand ? "#ffd600" : hovered ? Theme.controlHover : Theme.backgroundTertiary
                text: root.session.hand ? qsTr("Опустить руку") : qsTr("Поднять руку")
                onClicked: root.session.backend.raise_hand(!root.session.hand)
            }
            IconButton {
                objectName: "toggleChat"
                iconName: "chat"
                text: root.chatDetached ? qsTr("Показать окно чата") : qsTr("Чат")
                backgroundColor: root.chatOpen || root.chatDetached ? Theme.accentHover : hovered ? Theme.controlHover : Theme.backgroundTertiary
                onClicked: {
                    if (root.chatDetached) {
                        if (chatWindow.visibility === Window.Minimized)
                            chatWindow.showNormal()
                        chatWindow.requestActivate()
                    } else {
                        root.chatOpen = !root.chatOpen
                    }
                }
                Rectangle {
                    width: 10
                    height: width
                    radius: width / 2
                    anchors.right: parent.right
                    opacity: root.unread > 0 ? 1 : 0
                    scale: opacity
                    Behavior on opacity { Tween {} }
                    color: "#99bbf3"
                }
            }
            IconButton {
                iconName: "leave"
                text: qsTr("Выйти из встречи")
                implicitWidth: 68
                backgroundColor: hovered ? "#ff5869" : "#d83848"
                onClicked: root.session.backend.leave()
            }
        }
        Banner {
            objectName: "shareHint"
            message: root.session.reconnecting ? qsTr("Восстанавливаем связь · попытка %1").arg(root.session.reconnectAttempt)
                  : root.session.sharing === "pending" ? (Qt.platform.os === "osx"
                      ? qsTr("Проверяем доступ к экрану") : qsTr("Выберите окно или монитор"))
                  : root.session.sharing === "ready" ? qsTr("Экран выбран. Показ начнётся при подключении участников")
                  : ""
            color: root.session.reconnecting ? "#ffd485" : "#bebaff"
            Layout.alignment: Qt.AlignHCenter
        }
    }
}
