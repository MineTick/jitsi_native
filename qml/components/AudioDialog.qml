pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

SlidingDialog {
    id: root
    required property var session
    property bool loading: true
    property bool sending: false
    readonly property bool compact: parent.height < 620
    width: 468
    height: Math.min(implicitHeight, parent.height - 24)
    padding: compact ? 12 : 24

    function refresh() {
        loading = true
        session.backend.audio_devices()
    }

    Component.onCompleted: {
        open()
        refresh()
    }

    Connections {
        target: root.session.backend
        function onUpdate(kind, data) {
            if (kind !== "audio" || !root.loading)
                return
            const list = JSON.parse(data)
            if (input.count === 0) {
                sounds.checked = list.sounds
                chatSounds.checked = list.chatSounds
                bitrate.currentIndex = Math.max(0, bitrate.indexOfValue(list.bitrate || 96000))
                stereo.checked = !!list.stereo
                red.checked = !!list.red
                echoCancel.checked = !!list.echoCancel
                noiseSuppression.checked = !!list.noiseSuppression
                autoMic.checked = !!list.autoMic
            }
            input.load(list.inputs, list.input)
            output.load(list.outputs, list.output)
            root.loading = false
            if (!list.inputs.length && !list.outputs.length)
                root.session.warning(Qt.platform.os === "osx"
                    ? qsTr("Аудиоустройства не найдены. Проверьте настройки звука macOS.")
                    : qsTr("Доступен только системный звук. Проверьте PipeWire-Pulse или PulseAudio."))
        }
    }

    component AudioSwitch: AnimatedSwitch {
        enabled: !root.loading
    }

    component Picker: ComboBox {
        id: picker
        required property string label
        required property string glyph
        textRole: "name"
        valueRole: "id"
        enabled: !root.loading
        leftPadding: 46
        rightPadding: 36
        popup.enter: Transition { Tween { property: "opacity"; from: 0; to: 1; duration: Theme.durationReveal } }
        popup.exit: Transition { Tween { property: "opacity"; to: 0; duration: Theme.durationDismiss } }
        palette {
            buttonText: Theme.textPrimary
            text: Theme.textPrimary
            windowText: Theme.textPrimary
            window: "#282b42"
            base: "#282b42"
            dark: "#bcb9ee"
            highlight: "#6158d6"
            highlightedText: "white"
        }
        background: Rectangle {
            radius: 10
            color: picker.hovered ? "#333651" : "#292c44"
            border.color: picker.activeFocus ? "#9994ff" : "#4a4e70"
            Behavior on color { Tween {} }
            Behavior on border.color { Tween {} }
            Glyph {
                anchors.verticalCenter: parent.verticalCenter
                x: 13
                name: picker.glyph
                color: "#aaa6ff"
            }
        }
        contentItem: Label {
            text: root.loading ? qsTr("Поиск устройств...") : picker.displayText
            textFormat: Text.PlainText
            elide: Text.ElideRight
            verticalAlignment: Text.AlignVCenter
            color: Theme.textPrimary
            ToolTip.visible: truncated && picker.hovered && !picker.popup.visible
            ToolTip.text: text
        }
        delegate: ItemDelegate {
            id: option
            required property int index
            required property var modelData
            width: picker.width
            highlighted: picker.highlightedIndex === index
            contentItem: Label {
                text: option.modelData.name
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                color: "white"
            }
            background: Rectangle {
                color: option.highlighted ? "#6158d6" : "#282b42"
                Behavior on color { Tween {} }
            }
        }
        Accessible.name: label
        Layout.fillWidth: true
        Layout.preferredHeight: root.compact ? 42 : 50
        Layout.minimumWidth: 0

        function load(items, saved) {
            const id = currentValue ?? saved
            const options = [{id: "", name: qsTr("Системное по умолчанию")}, ...items]
            let selected = options.findIndex(item => item.id === id)
            if (selected === -1) {
                selected = options.length
                options.push({id, name: qsTr("Недоступно - используется системное")})
            }
            model = options
            currentIndex = selected
        }
    }

    contentItem: Flickable {
        id: viewport
        implicitHeight: settings.implicitHeight
        contentHeight: implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: ScrollBar {}
    }

    ColumnLayout {
        id: settings
        parent: viewport.contentItem
        width: parent.width
        spacing: root.compact ? 2 : 8
        Label {
            text: qsTr("Настройки звонка")
            font.pixelSize: 23
            font.weight: Font.DemiBold
            color: "#fafaff"
        }
        RowLayout {
            Layout.fillWidth: true
            ActionButton {
                text: qsTr("Основные")
                flat: root.sending
                Layout.fillWidth: true
                onClicked: root.sending = false
            }
            ActionButton {
                objectName: "audioProfile"
                text: qsTr("Передача")
                flat: !root.sending
                Layout.fillWidth: true
                onClicked: root.sending = true
            }
        }
        ColumnLayout {
            visible: root.sending
            enabled: !root.loading
            spacing: Theme.spacingS
            Layout.fillWidth: true
            Label { text: bitrate.label; color: "#d0d1e4" }
            Picker {
                id: bitrate
                objectName: "bitrate"
                label: qsTr("Целевой битрейт Opus")
                glyph: "stats"
                model: [64, 96, 128, 192].map(rate => ({
                    id: rate * 1000, name: rate + qsTr(" кбит/с") + (rate === 96 ? qsTr(" · по умолчанию") : "")
                }))
            }
            AudioSwitch {
                id: stereo
                objectName: "stereo"
                text: qsTr("Передавать оба канала микрофона")
            }
            AudioSwitch {
                id: red
                objectName: "opusRed"
                text: qsTr("Opus RED · защита от потерь")
            }
            AudioSwitch {
                id: echoCancel
                objectName: "echoCancel"
                text: qsTr("Подавлять эхо от динамиков")
            }
            AudioSwitch {
                id: noiseSuppression
                objectName: "noiseSuppression"
                text: qsTr("Подавлять фоновый шум")
            }
            Label {
                text: qsTr("Фильтры микрофона применяются при сохранении. Битрейт, стерео и RED изменятся при следующем входе. RED дублирует пакеты для защиты от потерь.")
                color: "#bfc1d8"
                font.pixelSize: 14
                wrapMode: Text.WordWrap
                Layout.fillWidth: true
            }
        }
        RowLayout {
            visible: !root.sending
            Label { text: output.label; color: "#d0d1e4"; Layout.fillWidth: true }
            ActionButton {
                visible: root.session.joined
                flat: true
                text: qsTr("Перезапустить вывод")
                onClicked: {
                    root.session.backend.restart_output()
                    root.close()
                }
            }
        }
        Picker { id: output; visible: !root.sending; objectName: "audioOutput"; label: qsTr("Динамики или наушники"); glyph: "speaker" }
        Label { visible: !root.sending; text: input.label; color: "#d0d1e4"; Layout.topMargin: 6 }
        Picker { id: input; visible: !root.sending; objectName: "audioInput"; label: qsTr("Микрофон"); glyph: "mic" }
        AudioSwitch {
            id: autoMic
            visible: !root.sending
            objectName: "autoMic"
            text: qsTr("Заменять отключённый микрофон системным")
        }
        AudioSwitch {
            id: sounds
            visible: !root.sending
            objectName: "entrySounds"
            text: qsTr("Звуки входа и выхода")
        }
        AudioSwitch {
            id: chatSounds
            visible: !root.sending
            objectName: "chatSounds"
            text: qsTr("Звук новых сообщений в чате")
        }
        AnimatedSwitch {
            id: keepScreenOn
            visible: !root.sending
            objectName: "keepScreenOn"
            text: qsTr("Не гасить экран во время звонка")
            checked: root.session.book.keepScreenOn
        }
    }

    footer: Item {
        implicitHeight: actions.implicitHeight + root.padding
        RowLayout {
            id: actions
            x: root.padding
            width: parent.width - 2 * x
            spacing: Theme.spacingS
            ActionButton {
                flat: true
                text: qsTr("Обновить")
                visible: !root.sending
                palette.windowText: "#bbb7ff"
                enabled: !root.loading
                onClicked: root.refresh()
            }
            Item { Layout.fillWidth: true }
            ActionButton {
                flat: true
                text: qsTr("Отмена")
                palette.windowText: "#d0d1e4"
                onClicked: root.reject()
            }
            ActionButton {
                objectName: "saveAudio"
                text: qsTr("Сохранить")
                enabled: !root.loading
                onClicked: {
                    const features = {stereo: stereo.checked, red: red.checked, autoMic: autoMic.checked,
                        echoCancel: echoCancel.checked, noiseSuppression: noiseSuppression.checked}
                    const error = root.session.backend.save_audio([input.currentValue, output.currentValue],
                        sounds.checked, chatSounds.checked, bitrate.currentValue,
                        Object.keys(features).filter(key => features[key]))
                    if (error)
                        root.session.warning(error)
                    else {
                        root.session.book.keepScreenOn = keepScreenOn.checked
                        if (root.session.joined)
                            root.session.backend.audio_devices()
                        root.accept()
                    }
                }
            }
        }
    }
}
