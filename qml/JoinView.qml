pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import "components"

Flickable {
    id: root
    required property var session
    property alias updates: updates
    property real entrance: 0
    readonly property bool compact: height < 500
    readonly property real headerHeight: actions.height + 24
    contentWidth: Math.max(width, 600, (brand.implicitWidth + actions.implicitWidth + 16) / 0.89)
    contentHeight: Math.max(height, headerHeight + content.implicitHeight + 8)
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar {}
    ScrollBar.horizontal: ScrollBar {}
    Component.onCompleted: entrance = 1
    Behavior on entrance { Tween { duration: Theme.durationReveal } }

    UpdatesDialog {
        id: updates
        session: root.session
    }

    Row {
        id: brand
        x: content.x
        y: (content.y - height) / 2
        spacing: Theme.spacingM
        Rectangle {
            width: 36
            height: width
            radius: 11
            color: "#7972ed"
            Glyph { anchors.centerIn: parent; name: "camera"; size: 23 }
        }
        Text {
            text: qsTr("Jitsi Meet")
            font.pixelSize: 21
            font.weight: Font.DemiBold
            color: "white"
            anchors.verticalCenter: parent.verticalCenter
        }
        Button {
            id: versionButton
            property real reveal: root.entrance === 1 && updates.version ? 1 : 0
            readonly property real expansion: smoothStep(Math.min(1, reveal * 2))
            readonly property real blend: smoothStep(Math.max(0, (reveal - 0.25) / 0.75))
            readonly property real expandedWidth: 24 + Math.max(actionRow.implicitWidth,
                metrics.advanceWidth(qsTr("Установить")) + 22, metrics.advanceWidth(qsTr("Загрузка %1%").arg(100)))
            readonly property bool showVersions: brand.x + x + expandedWidth + 28 + versionPair.implicitWidth <= actions.x
            objectName: "appVersion"
            anchors.verticalCenter: parent.verticalCenter
            anchors.alignWhenCentered: false
            text: updates.version ? actionText(updates.stage) : currentVersion.text
            visible: Qt.application.version !== ""
            enabled: !root.session.busy
            padding: 0
            horizontalPadding: 0
            implicitWidth: (currentVersion.implicitWidth + 16) * (1 - expansion) + expandedWidth * expansion
            implicitHeight: 24 + 8 * expansion
            contentItem: Item {
                clip: versionButton.reveal > 0 && versionButton.reveal < 1
                Label {
                    id: currentVersion
                    objectName: "versionNumber"
                    anchors {
                        centerIn: parent
                        alignWhenCentered: false
                        verticalCenterOffset: -16 * versionButton.blend
                    }
                    text: "v" + Qt.application.version
                    font.pixelSize: 12
                    font.weight: Font.Medium
                    color: "#cec9ff"
                    opacity: 1 - versionButton.blend
                    Accessible.ignored: true
                }
                Row {
                    id: actionRow
                    objectName: "updateCaption"
                    x: (versionButton.expandedWidth - width) / 2
                    anchors {
                        verticalCenter: parent.verticalCenter
                        alignWhenCentered: false
                        verticalCenterOffset: 16 * (1 - versionButton.blend)
                    }
                    opacity: versionButton.blend * updates.stageOpacity
                    spacing: 6
                    Glyph {
                        anchors.verticalCenter: parent.verticalCenter
                        visible: updates.shownStage !== "download"
                        name: updates.shownStage === "offer" ? "save" : "refresh"
                        size: 16
                        color: caption.color
                    }
                    Label {
                        id: caption
                        text: versionButton.actionText(updates.shownStage)
                        color: "#e1ddff"
                        font.pixelSize: 13
                        font.weight: Font.DemiBold
                        Accessible.ignored: true
                    }
                }
            }
            background: Rectangle {
                id: badgeFace
                radius: 7 + 9 * versionButton.expansion
                color: versionButton.down ? "#574b98"
                    : versionButton.hovered ? "#453d78" : updates.version ? "#302957" : "#27233e"
                border.color: versionButton.visualFocus ? "white" : updates.version ? "#6356a9" : "transparent"
                Behavior on color { Tween {} }
                Behavior on border.color { Tween {} }
                Item {
                    id: glow
                    objectName: "updateGlow"
                    anchors.fill: parent
                    z: -1
                    opacity: updates.shownStage === "offer" ? 1 : 0
                    visible: opacity > 0
                    Theme.SmoothToggle on opacity {}
                    Repeater {
                        model: glow.visible ? 12 : 0
                        Rectangle {
                            required property int index
                            anchors.fill: parent
                            anchors.margins: -1 - index
                            radius: badgeFace.radius + 1 + index
                            color: "#917aff"
                            opacity: versionButton.blend * 0.08 * (1 - index / 12)
                        }
                    }
                }
            }
            opacity: Math.max(0, root.entrance * 2 - 1)
            scale: 0.88 + 0.12 * opacity
            Accessible.name: qsTr("Обновления · %1").arg(text)
            Accessible.description: updates.versions
            onClicked: updates.open()
            // Width and text ease separately on a linear timeline
            Behavior on reveal {
                enabled: root.visible
                NumberAnimation { duration: 2 * (updates.version ? Theme.durationReveal : Theme.durationDismiss) }
            }
            FontMetrics { id: metrics; font: caption.font }
            Label {
                id: versionPair
                objectName: "updateVersionPair"
                x: versionButton.expandedWidth + Theme.spacingM
                anchors.verticalCenter: parent.verticalCenter
                anchors.alignWhenCentered: false
                font: currentVersion.font
                color: "#e1ddff"
                opacity: versionButton.showVersions && versionButton.reveal === 1 ? 1 : 0
                visible: versionButton.showVersions && opacity > 0
                Accessible.ignored: true
                Theme.SmoothToggle on opacity { enabled: root.visible && versionButton.showVersions }
                Binding on text {
                    when: !!updates.version
                    value: qsTr("v%1  \u2192  v%2").arg(Qt.application.version).arg(updates.version)
                    restoreMode: Binding.RestoreNone
                }
            }
            AnimatedToolTip {
                visible: !updates.visible && (versionButton.hovered || versionButton.visualFocus)
                text: updates.versions || qsTr("Обновления")
            }
            function smoothStep(t: real): real {
                return t * t * (3 - 2 * t)
            }
            function actionText(stage: string): string {
                if (stage === "install" || stage === "restart") return qsTr("Установка")
                if (stage === "download") return qsTr("Загрузка %1%").arg(updates.percent)
                return stage === "ready" ? qsTr("Установить") : qsTr("Обновить")
            }
        }
    }

    Row {
        id: actions
        objectName: "joinActions"
        spacing: 6
        anchors.right: content.right
        anchors.verticalCenter: brand.verticalCenter
        IconButton {
            id: copyLog
            objectName: "copyLastDiagnostics"
            visible: !root.session.joined && root.session.diagnostics.length > 0
            text: qsTr("Скопировать лог связи")
            iconName: "copy"
            iconSize: 19
            onClicked: root.session.copyDiagnostics()
        }
        IconButton {
            objectName: "saveLastDiagnostics"
            visible: copyLog.visible
            text: qsTr("Сохранить лог связи")
            iconName: "save"
            iconSize: 19
            onClicked: root.session.saveDiagnostics()
        }
        ActionButton {
            enabled: !root.session.busy
            text: qsTr("Мои комнаты")
            icon { source: "icons/star.svg"; color: "white"; width: 17; height: 17 }
            onClicked: rooms.active = true
        }
        ActionButton {
            enabled: !root.session.busy
            text: qsTr("Вход по XMPP")
            flat: true
            onClicked: {
                if (!linkField.text.trim())
                    join.enter()
                else
                    account.active = true
            }
        }
    }

    Loader {
        id: rooms
        active: false
        sourceComponent: RoomsDialog {
            session: root.session
            currentLink: linkField.text
            onSelected: link => {
                linkField.text = link
                displayName.restore()
                password.clear()
            }
            onClosed: {
                rooms.active = false
                displayName.forceActiveFocus()
            }
        }
    }

    Loader {
        id: account
        active: false
        sourceComponent: AccountDialog {
            link: linkField.text
            username: root.session.book.account(link)
            onLogin: (user, secret) => join.enter([user, secret])
            onClosed: account.active = false
        }
    }

    RowLayout {
        id: content
        width: Math.min(1150, root.contentWidth * 0.89)
        anchors.horizontalCenter: parent.horizontalCenter
        y: Math.max(root.headerHeight, (parent.height - height) / 2 + 16)
        spacing: Math.min(64, root.contentWidth * 0.052)

        Item {
            id: preview
            scale: 0.96 + 0.04 * root.entrance
            Layout.fillWidth: true
            Layout.preferredWidth: 560
            Layout.preferredHeight: Math.min(width * 0.76, root.height - 180)
            Layout.minimumHeight: 310

            Image {
                visible: !live.ready
                anchors.fill: parent
                source: "icons/waves.svg"
                sourceSize: Qt.size(width * Screen.devicePixelRatio, height * Screen.devicePixelRatio)
                Accessible.ignored: true
            }
            Avatar {
                anchors.centerIn: parent
                anchors.verticalCenterOffset: -22
                name: displayName.text.trim()
                opacity: live.ready ? 0 : 1
                scale: 0.9 + opacity * 0.1
                Behavior on opacity { Tween {} }
            }
            Loader {
                id: live
                readonly property bool ready: status === Loader.Ready && (item as Item).opacity === 1
                anchors.fill: parent
                active: root.session.camera && !root.session.busy
                sourceComponent: CameraPreview { session: root.session }
            }
            Text {
                anchors {
                    left: parent.left
                    top: parent.top
                    margins: 22
                }
                text: displayName.text.trim() || qsTr("Вы")
                width: parent.width - 44
                textFormat: Text.PlainText
                elide: Text.ElideRight
                font.pixelSize: 16
                font.weight: Font.DemiBold
                color: "white"
                style: Text.Outline
                styleColor: "#303045"
            }
            DeviceControls {
                anchors {
                    bottom: parent.bottom
                    bottomMargin: 24
                    horizontalCenter: parent.horizontalCenter
                }
                session: root.session
                enabled: !root.session.busy
            }
        }

        ColumnLayout {
            id: form
            opacity: Math.max(0, 1 - (1 - root.entrance) * 1.5)
            spacing: root.compact ? 6 : 12
            Layout.fillWidth: false
            Layout.preferredWidth: Math.min(380, root.width * 0.34)
            Layout.minimumWidth: 305

            Label {
                objectName: "joinTitle"
                text: qsTr("Войти во встречу")
                font.pixelSize: root.compact ? 24 : root.width < 900 ? 28 : 32
                font.weight: Font.DemiBold
                color: "#fafaff"
                Layout.bottomMargin: root.compact ? 0 : 10
            }
            RowLayout {
                Layout.fillWidth: true
                Layout.preferredHeight: root.compact ? 32 : 24
                Label { text: qsTr("Ссылка на встречу"); color: "#d0d1e4"; Layout.fillWidth: true }
                LinkButtons { book: root.session.book; link: linkField.text; nickname: displayName.text }
            }
            ChromaticTextField {
                id: linkField
                iconName: "link"
                placeholderText: "https://meet.jit.si/Room"
                clearable: true
                maximumLength: 8192
                focus: true
                enabled: !root.session.busy
                Layout.fillWidth: true
                Accessible.name: qsTr("Ссылка на встречу")
                onEditingFinished: if (!displayName.edited) displayName.restore()
                onAccepted: displayName.forceActiveFocus()
            }
            Label { text: qsTr("Ваше имя"); color: "#d0d1e4"; Layout.topMargin: 4 }
            ChromaticTextField {
                id: displayName
                property bool edited: false
                iconName: "person"
                text: root.session.book.lastName
                placeholderText: qsTr("Гость")
                maximumLength: 80
                enabled: !root.session.busy
                Layout.fillWidth: true
                Accessible.name: qsTr("Ваше имя")
                onTextEdited: edited = true
                onAccepted: join.enter()
                function restore() {
                    text = root.session.book.displayName(linkField.text)
                    edited = false
                }
            }
            ChromaticTextField {
                id: password
                iconName: "lock"
                placeholderText: qsTr("Пароль, если нужен")
                echoMode: TextInput.Password
                maximumLength: 512
                enabled: !root.session.busy
                Layout.fillWidth: true
                Accessible.name: qsTr("Пароль комнаты")
                onAccepted: join.enter()
            }
            ActionButton {
                id: join
                objectName: "join"
                implicitHeight: 50
                text: root.session.busy ? qsTr("Отменить") : qsTr("Присоединиться")
                icon {
                    source: root.session.busy ? "icons/close.svg" : "icons/arrow.svg"
                    color: "white"
                    width: 21
                    height: 21
                }
                font.pixelSize: 16
                spacing: hovered && !root.session.busy ? 12 : 6
                Behavior on spacing { Tween {} }
                Layout.fillWidth: true
                Layout.topMargin: root.compact ? 6 : 10
                LayoutMirroring.enabled: true
                onClicked: root.session.busy ? root.session.backend.leave() : enter()

                function enter(credentials) {
                    if (root.session.busy)
                        return
                    if (!linkField.text.trim()) {
                        root.session.warning(qsTr("Вставьте ссылку на встречу"))
                        linkField.forceActiveFocus()
                        return
                    }
                    root.session.book.remember(linkField.text, displayName.text, credentials?.[0] ?? "")
                    displayName.edited = false
                    root.session.join(linkField.text, displayName.text, password.text, credentials)
                    password.clear()
                }
            }
            StatusLabel {
                objectName: "joinStatus"
                color: "#c2bfdc"
                message: root.session.joined ? "" : root.session.status
                wrapMode: Text.Wrap
                maximumLineCount: 2
                elide: Text.ElideRight
                Layout.fillWidth: true
                Layout.preferredHeight: 42
            }
        }
    }
}
