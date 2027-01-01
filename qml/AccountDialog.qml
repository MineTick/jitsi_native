import QtQuick
import QtQuick.Layouts
import QtQuick.Controls.Basic
import "components"

PanelDialog {
    id: root
    required property string link
    required property string username
    signal login(string user, string secret)
    width: 390
    title: qsTr("Вход по XMPP")
    header: Label {
        text: root.title
        font.pixelSize: 23
        font.weight: Font.DemiBold
        color: "#fafaff"
        topPadding: root.padding
        leftPadding: root.padding
    }
    padding: 22
    Component.onCompleted: open()

    ColumnLayout {
        width: parent.width
        spacing: Theme.spacingM
        Label {
            color: "#d0d1e4"
            textFormat: Text.PlainText
            elide: Text.ElideRight
            text: root.link.trim().split(/[?#]/)[0]
            Layout.fillWidth: true
        }
        ChromaticTextField {
            id: loginField
            text: root.username
            placeholderText: qsTr("Логин XMPP")
            maximumLength: 255
            iconName: "person"
            focus: true
            Layout.fillWidth: true
            Accessible.name: placeholderText
            onAccepted: secret.forceActiveFocus()
        }
        ChromaticTextField {
            id: secret
            placeholderText: qsTr("Пароль учётной записи")
            maximumLength: 1024
            iconName: "lock"
            echoMode: TextInput.Password
            Layout.fillWidth: true
            Accessible.name: placeholderText
            onAccepted: if (submit.enabled) submit.click()
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            ActionButton { text: qsTr("Отмена"); flat: true; onClicked: root.reject() }
            ActionButton {
                id: submit
                text: qsTr("Войти")
                enabled: loginField.text.trim().length > 0 && secret.text.length > 0
                onClicked: {
                    root.login(loginField.text.trim(), secret.text)
                    secret.clear()
                    root.accept()
                }
            }
        }
    }
}
