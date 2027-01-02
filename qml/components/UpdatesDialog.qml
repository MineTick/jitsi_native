pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

SlidingDialog {
    id: root
    required property var session
    readonly property var preferences: session.book.settings
    readonly property bool supported: !!session.backend.updates_supported && session.backend.updates_supported()
    property string action
    property string version
    readonly property string versions: version ? qsTr("%1  \u2192  %2").arg(Qt.application.version).arg(version) : ""
    property int bytes
    property bool ready: false
    property string error
    property bool checked: false
    property int received: 0
    readonly property bool downloading: action === "download"
    readonly property bool installing: action === "install" || action === "restart"
    readonly property int percent: bytes ? Math.floor(100 * received / bytes) : 0
    readonly property string stage: action || (error ? "error" : ready ? "ready"
        : version ? "offer" : checked ? "current" : "idle")
    property string shownStage: "idle"
    property real orbit: 0
    readonly property real stageOpacity: Math.min(1, Math.abs(1 - 2 * orbit) * 1.3)
    property real details: version ? 1 : 0
    readonly property bool showingInstall: shownStage === "restart" || shownStage === "install"
    width: Math.min(496, parent.width - 32)
    padding: 18
    closePolicy: installing ? Popup.NoAutoClose : Popup.CloseOnEscape | Popup.CloseOnPressOutside
    Theme.SmoothToggle on details { enabled: root.visible }
    onClosed: {
        turn.stop()
        orbit = 0
        shownStage = stage
    }

    SequentialAnimation {
        id: turn
        Tween { target: root; property: "orbit"; to: 0.5; duration: Theme.durationDismiss; easing.type: Easing.InSine }
        // Pick up the latest result while the moon is behind the ridge
        ScriptAction { script: root.shownStage = root.stage }
        Tween { target: root; property: "orbit"; to: 1; duration: Theme.durationReveal; easing.type: Easing.OutSine }
        onFinished: {
            root.orbit = 0
            root.showResult()
        }
    }

    function showResult() {
        if (shownStage === stage || turn.running)
            return
        if (opened || (!visible && shownStage === "download" && ready))
            turn.start()
        else
            shownStage = stage
    }

    function request(operation: string): bool {
        if (!supported || action || session.busy || !session.backend.request_update(operation))
            return false
        error = ""
        if (operation === "download")
            received = 0
        action = operation
        showResult()
        return true
    }

    function megabytes(count: int): string {
        return (count / 1000000).toLocaleString(Qt.locale("ru_RU"), "f", 1)
    }

    function waitOnExit(): bool {
        return installing || (ready && preferences.installUpdatesOnExit && request("install"))
    }

    Timer {
        interval: 3000
        running: root.supported && root.preferences.checkUpdates && !root.session.busy && !root.action && !root.checked
        onTriggered: root.request("check")
    }

    Connections {
        target: root.session.backend
        function onUpdate(kind, data) {
            if (kind === "update-progress" && root.downloading) {
                root.received = Math.min(root.bytes, Math.max(root.received, Number(data) || 0))
                return
            }
            if (kind !== "updates")
                return
            const result = JSON.parse(data)
            const exiting = root.action === "install"
            root.checked = true
            root.action = ""
            root.version = result.version || ""
            root.ready = !!result.ready
            if (result.size)
                root.bytes = result.size
            if (result.installed) {
                Qt.quit()
            } else if (result.error) {
                root.error = result.error
                if (exiting) {
                    root.session.quitting = false
                    root.session.warning(root.error)
                }
            } else if (root.version && !root.ready && root.preferences.downloadUpdates) {
                root.request("download")
            } else if (root.ready && !root.visible && !root.session.busy) {
                root.session.notice(qsTr("Версия %1 готова к установке").arg(root.version))
            }
            root.showResult()
        }
    }

    component Preference: AnimatedSwitch {
        id: option
        implicitHeight: 46
        horizontalPadding: 8
        indicator.x: width - indicator.width - rightPadding
        background: Rectangle {
            radius: 9
            color: option.hovered ? "#242427" : "transparent"
            Behavior on color { Tween {} }
        }
        contentItem: Label {
            text: option.text
            color: "#e9e9f1"
            verticalAlignment: Text.AlignVCenter
            rightPadding: option.indicator.width + 12
            wrapMode: Text.Wrap
        }
    }

    contentItem: Loader {
        active: root.visible
        sourceComponent: DialogBody {}
    }

    component DialogBody: ColumnLayout {
        spacing: 16
        Item {
            implicitHeight: 136
            clip: root.orbit > 0 || root.reveal < 1
            Layout.fillWidth: true
            Image {
                anchors.fill: parent
                source: "../icons/update.svg"
                cache: false
                sourceSize: Qt.size(920, 272)
            }
            Item {
                id: symbol
                readonly property bool busy: root.shownStage === "check" || root.showingInstall
                readonly property real angle: Math.PI * (2 * root.orbit + root.reveal - 1)
                objectName: "updateIcon"
                x: parent.width * 378 / 460 + 42 * Math.sin(angle) - width / 2
                y: parent.height / 2 + 50 * (1 - Math.cos(angle)) - height / 2
                width: 36
                height: 36
                Image {
                    anchors.centerIn: parent
                    width: 104
                    height: 104
                    source: "../icons/update-moon.svg"
                    cache: false
                    sourceSize: Qt.size(208, 208)
                }
                Glyph {
                    anchors.centerIn: parent
                    color: root.shownStage === "error" ? "#ad294a" : "#493996"
                    name: root.shownStage === "error" ? "alert" : ["ready", "current"].includes(root.shownStage)
                          ? "check" : root.shownStage === "offer" ? "save" : "refresh"
                    size: 30
                    visible: !symbol.busy && root.shownStage !== "download"
                }
                BusyIndicator {
                    anchors.fill: parent
                    running: root.visible && symbol.busy
                    visible: running
                    palette.dark: "#493996"
                }
                Label {
                    anchors.centerIn: parent
                    visible: root.shownStage === "download"
                    color: "#42318c"
                    text: qsTr("%1%").arg(root.percent)
                    font.weight: Font.DemiBold
                    font.pixelSize: 16
                }
            }
            Image {
                anchors.fill: parent
                source: "../icons/update-horizon.svg"
                sourceSize: Qt.size(920, 272)
            }
            ColumnLayout {
                anchors {
                    left: parent.left
                    leftMargin: 20
                    verticalCenter: parent.verticalCenter
                }
                width: parent.width * 0.64
                spacing: 0
                Label {
                    objectName: "updateStatus"
                    opacity: root.stageOpacity
                    color: "white"
                    font.pixelSize: 21
                    font.weight: Font.DemiBold
                    wrapMode: Text.Wrap
                    text: {
                        switch (root.shownStage) {
                        case "error": return qsTr("Обновление не удалось")
                        case "restart":
                        case "install": return qsTr("Устанавливаем обновление")
                        case "download": return qsTr("Скачиваем обновление")
                        case "check": return qsTr("Проверяем обновления")
                        case "ready": return qsTr("Готово к установке")
                        case "offer": return qsTr("Доступна новая версия")
                        case "current": return qsTr("У вас последняя версия")
                        default: return qsTr("Обновления")
                        }
                    }
                    Layout.fillWidth: true
                }
                Label {
                    objectName: "updateVersions"
                    color: "#d9d4f7"
                    font.pixelSize: 15
                    font.weight: Font.Medium
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: root.versions || qsTr("Jitsi Native %1").arg(Qt.application.version)
                    Layout.fillWidth: true
                    Layout.topMargin: 7
                }
                Button {
                    id: notes
                    enabled: !!root.version && !root.installing && root.details === 1
                    opacity: root.details * (root.installing ? 0.5 : 1)
                    visible: opacity > 0
                    clip: root.details < 1
                    text: qsTr("Что нового")
                    padding: 0
                    implicitHeight: 30
                    font.pixelSize: 14
                    font.weight: Font.Medium
                    icon { source: "../icons/detach.svg"; width: 14; height: 14; color: "#c8c0ff" }
                    palette.buttonText: hovered ? "white" : "#c8c0ff"
                    background: Rectangle {
                        color: "transparent"
                        border.color: notes.visualFocus ? "white" : "transparent"
                        radius: 4
                    }
                    LayoutMirroring.enabled: true
                    Layout.preferredHeight: 30 * root.details
                    Layout.topMargin: 7 * root.details
                    onClicked: Qt.openUrlExternally("https://github.com/MineTick/jitsi_native/releases/tag/v" + root.version)
                }
            }
        }
        Label {
            property real reveal: !root.supported || root.error ? 1 : 0
            objectName: "updateMessage"
            visible: reveal > 0
            opacity: reveal
            clip: reveal < 1
            color: root.supported ? "#ffb5bb" : "#c2bfdc"
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            Layout.fillWidth: true
            Layout.preferredHeight: implicitHeight * reveal
            Layout.bottomMargin: -16 * (1 - reveal)
            Binding on text {
                when: !!root.error || !root.supported
                value: root.error || qsTr("Для автоматических обновлений установите приложение из GitHub Releases.")
                restoreMode: Binding.RestoreNone
            }
            Theme.SmoothToggle on reveal { enabled: root.visible }
        }
        ColumnLayout {
            visible: root.supported
            enabled: !root.installing
            spacing: 1
            Preference {
                text: qsTr("Проверять при запуске")
                checked: root.preferences.checkUpdates
                onToggled: root.preferences.checkUpdates = checked
            }
            Preference {
                text: qsTr("Скачивать автоматически")
                checked: root.preferences.downloadUpdates
                onToggled: root.preferences.downloadUpdates = checked
            }
            Preference {
                text: qsTr("Устанавливать при выходе")
                checked: root.preferences.installUpdatesOnExit
                onToggled: root.preferences.installUpdatesOnExit = checked
            }
        }
        Rectangle { implicitHeight: 1; color: "#303035"; Layout.fillWidth: true }
        Item {
            implicitHeight: 40
            Layout.fillWidth: true
            Label {
                anchors.verticalCenter: parent.verticalCenter
                visible: root.showingInstall
                opacity: root.stageOpacity
                text: root.shownStage === "restart" ? qsTr("После установки приложение перезапустится")
                                                : qsTr("После установки приложение закроется")
                color: "#c2bfdc"
                font.pixelSize: 14
            }
            Item {
                anchors.fill: parent
                enabled: !root.installing
                visible: !root.showingInstall
                opacity: root.installing ? root.stageOpacity : 1
                ActionButton {
                    objectName: "dismissUpdate"
                    text: root.shownStage === "download" ? qsTr("Скрыть")
                          : root.shownStage === "offer" || root.shownStage === "ready" ? qsTr("Позже") : qsTr("Закрыть")
                    flat: true
                    onClicked: root.close()
                }
                ActionButton {
                    id: primary
                    readonly property string restartText: qsTr("Установить и перезапустить")
                    objectName: "updateAction"
                    anchors.right: parent.right
                    visible: root.supported
                    enabled: !root.action && !root.session.busy && root.shownStage === root.stage && root.stageOpacity > 0.6
                    padding: 0
                    horizontalPadding: 0
                    clip: true
                    opacity: root.session.busy || root.action === "check" ? 0.55 : 1
                    text: root.shownStage === "download" ? qsTr("%1 из %2 МБ")
                              .arg(root.megabytes(progress.value)).arg(root.megabytes(progress.to))
                          : root.shownStage === "ready" ? restartText
                          : root.shownStage === "offer" ? qsTr("Скачать · %1 МБ").arg(root.megabytes(root.bytes))
                          : root.shownStage === "error" ? qsTr("Повторить")
                          : root.shownStage === "check" ? qsTr("Проверяем...") : qsTr("Проверить обновления")
                    width: implicitWidth
                    contentItem: Item {
                        implicitWidth: 36 + (root.downloading || root.ready || root.shownStage === "download"
                            ? restartWidth.advanceWidth : caption.implicitWidth)
                        TextMetrics { id: restartWidth; font: primary.font; text: primary.restartText }
                        ProgressBar {
                            id: progress
                            property real fill: root.ready ? 1 : position
                            objectName: "downloadProgress"
                            anchors.fill: parent
                            opacity: root.downloading ? 1 : 0
                            visible: opacity > 0
                            to: Math.max(root.bytes, 1)
                            value: root.received
                            background: Rectangle { radius: 10; color: "#263959" }
                            contentItem: Item {
                                Rectangle {
                                    width: parent.width * progress.fill
                                    height: parent.height
                                    radius: 10
                                    color: "#306cd0"
                                }
                            }
                            Accessible.name: qsTr("Загрузка обновления")
                            Behavior on fill { enabled: root.visible; Tween {} }
                            Theme.SmoothToggle on opacity { enabled: root.visible }
                        }
                        Label {
                            id: caption
                            anchors.centerIn: parent
                            opacity: root.stageOpacity
                            text: primary.text
                            color: "white"
                            font: primary.font
                        }
                    }
                    onClicked: root.request(root.ready ? "restart" : root.version ? "download" : "check")
                    Behavior on width { enabled: root.visible; Tween { duration: Theme.durationReveal } }
                }
            }
        }
    }
}
