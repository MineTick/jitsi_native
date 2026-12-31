pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import "components"

Flickable {
    id: root
    required property var session
    readonly property bool compact: height < 500
    readonly property real headerHeight: actions.height + 24
    contentWidth: Math.max(width, 600, (brand.implicitWidth + actions.implicitWidth + 16) / 0.89)
    contentHeight: Math.max(height, headerHeight + content.implicitHeight + 8)
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar {}
    ScrollBar.horizontal: ScrollBar {}
    property real entrance: 0
    Component.onCompleted: entrance = 1
    Behavior on entrance { Tween { ms: 260 } }

    Row {
        id: brand
        x: content.x
        y: (content.y - height) / 2
        spacing: 12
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
        Label {
            objectName: "appVersion"
            anchors.verticalCenter: parent.verticalCenter
            text: "v" + Qt.application.version
            visible: Qt.application.version !== ""
            font.pixelSize: 12
            font.weight: Font.Medium
            color: "#cec9ff"
            padding: 3
            leftPadding: 8
            rightPadding: 8
            background: Rectangle { radius: 7; color: "#27233e" }
            opacity: Math.max(0, root.entrance * 2 - 1)
            scale: 0.88 + 0.12 * opacity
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
                Behavior on opacity { Tween { ms: 180 } }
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
                Behavior on spacing { Tween { ms: 150 } }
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
