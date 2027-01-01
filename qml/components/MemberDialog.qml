pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls.Basic

PanelDialog {
    id: root
    required property var session
    required property string memberKey
    required property bool pinned
    readonly property int index: session.find(memberKey)
    readonly property var person: index >= 0 ? session.tiles.get(index) : null
    readonly property bool all: memberKey === ""
    readonly property bool remote: memberKey.startsWith("peer:")
    readonly property bool peer: remote && !!person?.member
    readonly property bool allowed: session.moderator && (all || peer)
    readonly property string displayTitle: session.displayName(memberKey, person?.name ?? "")
    property bool details: false
    property string pending
    signal pin()
    width: Math.min(438, parent.width - 40)
    padding: 21
    onPersonChanged: if (!all && !person) reject()
    onAllowedChanged: if (!allowed && pending) reject()
    Component.onCompleted: {
        if (all)
            pending = "mute-all"
        open()
    }

    function apply(action: string) {
        if (allowed)
            session.backend.moderate(action, memberKey)
        close()
    }

    contentItem: ColumnLayout {
        spacing: 10
        RowLayout {
            spacing: Theme.spacingM
            Avatar {
                name: root.displayTitle
                visible: !root.all
                Layout.preferredWidth: 44
                Layout.preferredHeight: 44
            }
            ColumnLayout {
                spacing: 3
                Label {
                    text: root.all ? qsTr("Все участники") : root.displayTitle
                    color: "white"
                    font.pixelSize: 19
                    font.weight: Font.DemiBold
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                Label {
                    text: root.person?.screen ? qsTr("Показ экрана")
                        : root.person?.moderator ? qsTr("Модератор") : qsTr("Участник")
                    visible: !root.all
                    color: "#c2c2c2"
                }
            }
            IconButton {
                objectName: "snapshot"
                visible: !root.pending && !!root.person?.frame
                iconName: "camera"
                text: qsTr("Сохранить кадр в PNG")
                onClicked: {
                    root.session.backend.snapshot(Number(root.person.frame.split("/")[3]))
                    root.close()
                }
            }
            IconButton { iconName: "close"; text: qsTr("Закрыть"); onClicked: root.reject() }
        }
        RowLayout {
            visible: !root.pending && root.peer
            IconButton {
                iconName: "speaker"
                text: qsTr("Вернуть громкость 100%")
                iconColor: root.person?.gain === 0 ? "#ff939d" : "#99bbf3"
                onClicked: root.session.mix(root.memberKey, 100, root.person.solo)
            }
            Slider {
                id: volume
                objectName: "volume"
                to: 200
                stepSize: 1
                value: root.person?.gain ?? 100
                background: Rectangle {
                    x: volume.leftPadding
                    y: (volume.height - height) / 2
                    width: volume.availableWidth
                    height: 6
                    radius: 3
                    color: "#48484e"
                    Rectangle {
                        width: parent.width * volume.visualPosition
                        height: parent.height
                        radius: 3
                        color: volume.value > 100 ? "#ffd478" : "#79adff"
                        Behavior on color { Tween {} }
                    }
                }
                Accessible.name: qsTr("Громкость участника")
                Layout.fillWidth: true
                onMoved: root.session.mix(root.memberKey, value, root.person.solo)
            }
            Label {
                text: Math.round(volume.value) + "%"
                color: volume.value > 100 ? "#ffd478" : "white"
                horizontalAlignment: Text.AlignRight
                Layout.minimumWidth: 48
            }
            ActionButton {
                objectName: "solo"
                text: qsTr("Соло")
                flat: !root.person?.solo
                Accessible.checkable: true
                Accessible.checked: !flat
                ToolTip.visible: hovered
                ToolTip.text: qsTr("Слышать только участников с включённым соло")
                onClicked: root.session.mix(root.memberKey, root.person.gain, !root.person.solo)
            }
        }
        RowLayout {
            visible: !root.pending && !!root.person
            Layout.fillWidth: true
            ActionButton {
                text: root.pinned ? qsTr("Открепить") : qsTr("Закрепить у меня")
                Layout.fillWidth: true
                onClicked: {
                    root.pin()
                    root.close()
                }
            }
            ActionButton {
                objectName: "details"
                visible: root.allowed
                flat: true
                text: root.details ? qsTr("Модерация") : qsTr("Настроить")
                onClicked: root.details = !root.details
            }
        }
        ColumnLayout {
            visible: !root.pending && root.remote && (root.details || !root.allowed)
            spacing: 10
            Layout.fillWidth: true
            RowLayout {
                visible: root.peer
                ChromaticTextField {
                    id: nickname
                    objectName: "alias"
                    maximumLength: 60
                    placeholderText: qsTr("Имя только для меня")
                    text: root.session.aliases[root.memberKey] || ""
                    clearable: true
                    Accessible.name: placeholderText
                    Layout.fillWidth: true
                    onAccepted: root.session.rename(root.memberKey, text)
                }
                IconButton {
                    text: qsTr("Применить имя")
                    iconName: "check"
                    onClicked: nickname.accepted()
                }
            }
            Label {
                text: root.person?.screen ? qsTr("Качество экрана") : qsTr("Качество камеры")
                color: "#bfc1d8"
            }
            RowLayout {
                ComboBox {
                    id: quality
                    objectName: "streamQuality"
                    readonly property var limits: [-1, 0, 180, 360, 720, 900, 1080]
                    model: [qsTr("По умолчанию"), qsTr("Не получать"), "180p", "360p", "720p", "900p", "1080p"]
                    currentIndex: limits.indexOf(root.person?.limit ?? -1)
                    palette { buttonText: "white"; dark: "#bcb9ee"; window: "#242428"; text: "white"; highlight: Theme.accentHover }
                    background: Rectangle {
                        radius: 10
                        color: quality.hovered ? "#333651" : "#292c44"
                        border.color: quality.activeFocus ? "#9994ff" : "#4a4e70"
                        implicitHeight: 40
                    }
                    onActivated: i => root.session.receiveVideo(root.memberKey, limits[i], root.person.priority)
                    Layout.fillWidth: true
                    Accessible.name: qsTr("Качество приёма видео")
                }
                ActionButton {
                    objectName: "priority"
                    text: qsTr("Приоритет")
                    flat: !root.person?.priority
                    enabled: root.person?.limit !== 0
                    Accessible.checkable: true
                    Accessible.checked: !flat
                    onClicked: root.session.receiveVideo(root.memberKey, root.person.limit, !root.person.priority)
                }
            }
            Label {
                text: root.peer && root.session.soloCount ? qsTr("Слышны только участники с включённым соло.")
                    : qsTr("Эти настройки действуют только у вас до выхода из встречи.")
                wrapMode: Text.Wrap
                font.pixelSize: 14
                color: "#bfc1d8"
                Layout.fillWidth: true
            }
        }
        ColumnLayout {
            visible: !root.pending && root.allowed && !root.details
            Layout.fillWidth: true
            ActionButton {
                objectName: "muteMic"
                text: qsTr("Выключить микрофон")
                enabled: !!root.person?.mic
                flat: true
                Layout.fillWidth: true
                onClicked: root.apply("audio")
            }
            ActionButton {
                text: qsTr("Выключить камеру")
                enabled: !!root.person?.camera
                flat: true
                Layout.fillWidth: true
                onClicked: root.apply("video")
            }
            ActionButton {
                objectName: "promote"
                text: qsTr("Назначить модератором")
                visible: !root.person?.moderator
                flat: true
                Layout.fillWidth: true
                onClicked: root.pending = "promote"
            }
            ActionButton {
                objectName: "kick"
                text: qsTr("Удалить из встречи")
                flat: true
                palette.windowText: "#ff939d"
                Layout.fillWidth: true
                onClicked: root.pending = "kick"
            }
        }
        Label {
            visible: !!root.pending
            text: root.all ? qsTr("Выключить микрофоны всех остальных участников? Ваш микрофон останется без изменений.")
                : root.pending === "kick" ? qsTr("Удалить участника из этой встречи?")
                : qsTr("Дать участнику права модератора в этой комнате?")
            color: "#eee"
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        RowLayout {
            visible: !!root.pending
            Layout.alignment: Qt.AlignRight
            ActionButton { text: qsTr("Отмена"); flat: true; onClicked: root.reject() }
            ActionButton {
                objectName: "confirm"
                text: root.all ? qsTr("Выключить") : root.pending === "kick" ? qsTr("Удалить") : qsTr("Назначить")
                enabled: root.allowed
                onClicked: root.apply(root.pending)
            }
        }
    }
}
