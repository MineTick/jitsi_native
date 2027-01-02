pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../qml"
import "../qml/components"

Item {
    id: root
    width: 760
    height: 540

    Component {
        id: fixture
        UpdatesDialog {
            session: UpdateSession {}
        }
    }
    Component { id: preview; UpdatePreview {} }
    Component {
        id: lobbyFixture
        JoinView {
            width: root.width
            height: root.height
            session: UpdateSession {}
        }
    }

    TestCase {
        property var dialog
        property var backend
        name: "Updates"
        when: windowShown
        function init() {
            dialog = createTemporaryObject(fixture, root)
            backend = dialog.session.backend
        }
        function test_closedDialogReleasesContent() {
            verify(!findChild(dialog.contentItem, "updateIcon"))
            dialog.open()
            tryCompare(dialog, "opened", true)
            verify(!!findChild(dialog.contentItem, "updateIcon"))
            dialog.close()
            tryCompare(dialog, "visible", false)
            tryVerify(() => !findChild(dialog.contentItem, "updateIcon"))
        }
        function test_manual() {
            dialog.open()
            tryCompare(dialog, "opened", true)
            const button = findChild(dialog.contentItem, "updateAction")
            mouseClick(button)
            compare(backend.lastAction, "check")
            verify(!button.enabled)
            backend.offer(false)
            compare(backend.count, 1)
            tryCompare(button, "enabled", true)
            mouseClick(button)
            compare(backend.lastAction, "download")
            const progress = findChild(dialog.contentItem, "downloadProgress")
            const versions = findChild(dialog.contentItem, "updateVersions")
            verify(!!versions && versions.visible)
            compare(versions.text, Qt.application.version + "  \u2192  0.4.0")
            backend.update("update-progress", "6250000")
            compare(dialog.percent, 50)
            compare(progress.position, 0.5)
            backend.update("update-progress", "12500000")
            verify(!dialog.ready && !dialog.waitOnExit())
            backend.offer(true)
            verify(dialog.ready)
            verify(!dialog.waitOnExit())
            tryCompare(button, "enabled", true)
            tryVerify(() => button.width >= Math.floor(button.implicitWidth))
            mouseClick(button)
            compare(backend.lastAction, "restart")
            verify(versions.visible && versions.text.endsWith("0.4.0"))
            verify(dialog.waitOnExit())
            compare(backend.count, 3)
        }
        function test_downloadTakesOverAction() {
            backend.offer(false)
            dialog.open()
            tryCompare(dialog, "opened", true)
            const button = findChild(dialog.contentItem, "updateAction")
            const progress = findChild(dialog.contentItem, "downloadProgress")
            const status = findChild(dialog.contentItem, "updateStatus")
            const icon = findChild(dialog.contentItem, "updateIcon")
            const edge = button.mapToItem(root, button.width, button.height / 2)
            const height = dialog.height
            mouseClick(button)
            backend.update("update-progress", "6250000")
            tryCompare(progress, "visible", true)
            const track = progress.mapToItem(root, progress.width, progress.height / 2)
            fuzzyCompare(track.x, edge.x, 1)
            fuzzyCompare(track.y, edge.y, 1)
            tryCompare(status, "text", "Скачиваем обновление")
            tryCompare(status, "opacity", 1)
            compare(icon.opacity, 1)
            compare(dialog.height, height)
            mouseClick(progress)
            compare(backend.count, 1)
            backend.update("update-progress", "12500000")
            verify(!button.enabled)
            backend.offer(true)
            tryCompare(status, "text", "Готово к установке")
            tryCompare(button, "enabled", true)
            tryCompare(progress, "visible", false)
            compare(button.text, "Установить и перезапустить")
            compare(dialog.height, height)
            mouseClick(button)
            tryCompare(status, "text", "Устанавливаем обновление")
            verify(!button.enabled)
            compare(backend.lastAction, "restart")
        }
        function test_moonFollowsLatestResult() {
            dialog.open()
            tryCompare(dialog, "opened", true)
            const moon = findChild(dialog.contentItem, "updateIcon")
            const origin = Qt.point(moon.x, moon.y)
            const button = findChild(dialog.contentItem, "updateAction")
            mouseClick(button)
            tryVerify(() => dialog.orbit > 0 || dialog.shownStage === "check")
            if (dialog.orbit > 0 && dialog.orbit < 0.5) {
                verify(moon.x > origin.x && moon.y > origin.y)
                compare(dialog.shownStage, "idle")
            }
            backend.offer(false)
            tryCompare(dialog, "shownStage", "offer")
            tryCompare(dialog, "orbit", 0)
            fuzzyCompare(moon.x, origin.x, 0.01)
            fuzzyCompare(moon.y, origin.y, 0.01)
            compare(button.enabled, true)
            compare(backend.count, 1)
        }
        function test_retryAndHideDuringOrbit() {
            backend.offer(false)
            dialog.open()
            tryCompare(dialog, "opened", true)
            const button = findChild(dialog.contentItem, "updateAction")
            const message = findChild(dialog.contentItem, "updateMessage")
            const height = dialog.height
            mouseClick(button)
            backend.update("update-progress", "6250000")
            tryCompare(dialog, "shownStage", "download")
            backend.update("updates", JSON.stringify({error: "Соединение прервано"}))
            if (dialog.shownStage === "download")
                compare(dialog.percent, 50)
            tryCompare(button, "enabled", true)
            compare(button.text, "Повторить")
            compare(message.text, "Соединение прервано")
            tryVerify(() => message.visible && dialog.height > height)
            mouseClick(button)
            compare(backend.lastAction, "check")
            keyClick(Qt.Key_Escape)
            tryCompare(dialog, "visible", false)
            backend.update("updates", "{}")
            dialog.open()
            tryCompare(dialog, "opened", true)
            compare(dialog.orbit, 0)
            compare(dialog.shownStage, "current")
            tryCompare(dialog, "height", height)
            verify(!message.visible)
            compare(backend.count, 2)
        }
        function test_modalSlidesFromBottomForBothBadges() {
            const previous = Qt.application.version
            try {
                Qt.application.version = "0.3.0"
                const lobby = createTemporaryObject(lobbyFixture, root)
                const badge = findChild(lobby, "appVersion")
                const panel = lobby.updates
                function verifySlide() {
                    verify(panel.modal)
                    compare(panel.scale, 1)
                    compare(panel.opacity, 1)
                    fuzzyCompare(panel.height, panel.implicitHeight, 1)
                    const top = panel.background.mapToItem(root, panel.width / 2, 0)
                    fuzzyCompare(top.x, root.width / 2, 1)
                    const centerY = (root.height - panel.height) / 2
                    fuzzyCompare(top.y, root.height + (centerY - root.height) * panel.reveal, 1)
                }
                tryCompare(lobby, "entrance", 1)
                for (const offer of [false, true]) {
                    compare(badge.text, offer ? "Обновить" : "v0.3.0")
                    mouseClick(badge)
                    verifySlide()
                    tryVerify(() => panel.reveal > 0)
                    verifySlide()
                    tryCompare(panel, "opened", true)
                    verifySlide()
                    if (!offer) {
                        lobby.session.backend.offer(false)
                        tryCompare(badge, "reveal", 1)
                        verifySlide()
                    }
                    mouseClick(badge)
                    tryVerify(() => panel.reveal < 1)
                    if (panel.visible)
                        verifySlide()
                    tryCompare(panel, "visible", false)
                }
            } finally {
                Qt.application.version = previous
            }
        }
        function test_earlyOfferWaitsForVersionBadge() {
            const previous = Qt.application.version
            try {
                Qt.application.version = "0.3.1"
                const lobby = createTemporaryObject(lobbyFixture, root)
                const badge = findChild(lobby, "appVersion")
                const caption = findChild(badge, "updateCaption")
                let entranceAtStart = -1
                badge.revealChanged.connect(() => {
                    if (badge.reveal > 0 && entranceAtStart < 0)
                        entranceAtStart = lobby.entrance
                })
                lobby.session.backend.offer(false)
                tryCompare(caption, "opacity", 1)
                compare(entranceAtStart, 1)
                verify(badge.visible)
                compare(badge.width, badge.expandedWidth)
            } finally {
                Qt.application.version = previous
            }
        }
        function test_offerGlowAndVersionPair() {
            const previous = Qt.application.version
            try {
                Qt.application.version = "0.3.1-dev.1234"
                const lobby = createTemporaryObject(lobbyFixture, root, {width: 1080})
                const badge = findChild(lobby, "appVersion")
                badge.hoverEnabled = true
                const pair = findChild(badge, "updateVersionPair")
                const glow = findChild(badge, "updateGlow")
                tryCompare(lobby, "entrance", 1)
                verify(!!pair && !!glow)
                verify(!pair.visible && !glow.visible)
                mouseMove(root, 10, 10)
                let revealAtFirstFrame = -1
                pair.opacityChanged.connect(() => {
                    if (pair.opacity > 0 && revealAtFirstFrame < 0)
                        revealAtFirstFrame = badge.reveal
                })
                lobby.session.backend.offer(false, "0.3.2-dev.12345")
                const textX = pair.x
                tryCompare(badge, "reveal", 1)
                tryCompare(glow, "opacity", 1)
                verify(glow.visible && !badge.hovered)
                tryCompare(pair, "opacity", 1)
                compare(revealAtFirstFrame, 1)
                fuzzyCompare(pair.x, textX, 0.5)
                compare(pair.text, "v0.3.1-dev.1234  \u2192  v0.3.2-dev.12345")
                mouseMove(badge, badge.width / 2, badge.height / 2)
                tryCompare(badge, "hovered", true)
                compare(glow.opacity, 1)
                mouseMove(root, 10, 10)
                lobby.width = 760
                lobby.session.diagnostics = ["joined"]
                tryCompare(pair, "visible", false)
                lobby.width = 1080
                tryCompare(pair, "opacity", 1)
                verify(lobby.updates.request("download"))
                tryCompare(glow, "visible", false)
                verify(pair.visible)
            } finally {
                Qt.application.version = previous
            }
        }
        function test_badgeAndDialogMotion() {
            const previous = Qt.application.version
            try {
                Qt.application.version = "0.3.1-dev.1234"
                const lobby = createTemporaryObject(lobbyFixture, root)
                const badge = findChild(lobby, "appVersion")
                const panel = lobby.updates
                const mock = lobby.session.backend
                tryCompare(lobby, "entrance", 1)
                const start = badge.width
                function verifyCentered(item) {
                    const center = item.mapToItem(badge, item.width / 2, item.height / 2)
                    fuzzyCompare(center.x, badge.width / 2, 0.5)
                    fuzzyCompare(center.y, badge.height / 2, 0.5)
                }
                verifyCentered(findChild(badge, "versionNumber"))
                badge.forceActiveFocus()
                mock.offer(false, "0.3.2-dev.12345")
                tryCompare(badge, "reveal", 1)
                verify(badge.activeFocus)
                verifyCentered(findChild(badge, "updateCaption"))
                lobby.width = 1080
                tryCompare(badge, "showVersions", true)
                lobby.width = root.width
                lobby.session.diagnostics = ["joined"]
                tryCompare(badge, "showVersions", false)
                verify(badge.mapToItem(findChild(lobby, "joinActions"), badge.width, 0).x < 0)
                mouseClick(badge)
                tryVerify(() => panel.reveal > 0)
                const opening = panel.reveal
                panel.close()
                if (opening < 1)
                    compare(panel.reveal, opening)
                panel.open()
                tryCompare(panel, "opened", true)
                compare(panel.reveal, 1)
                const versions = findChild(panel.contentItem, "updateVersions")
                compare(versions.text, "0.3.1-dev.1234  \u2192  0.3.2-dev.12345")
                verify(panel.request("download"))
                mock.update("update-progress", "6250000")
                waitForRendering(badge)
                verifyCentered(findChild(badge, "updateCaption"))
                verify(versions.visible && !versions.truncated)
                keyClick(Qt.Key_Escape)
                tryCompare(panel, "visible", false)
                compare(panel.reveal, 0)
                mouseClick(badge)
                if (!panel.reveal)
                    fuzzyCompare(panel.background.mapToItem(root, 0, 0).y, root.height, 1)
                tryCompare(panel, "opened", true)
                keyClick(Qt.Key_Escape)
                tryCompare(panel, "visible", false)
                mock.update("updates", JSON.stringify({error: "отозвано"}))
                tryCompare(badge, "reveal", 0)
                compare(badge.width, start)
                compare(mock.count, 1)
            } finally {
                Qt.application.version = previous
            }
        }
        function test_deferDoesNotDownload() {
            verify(dialog.request("check"))
            backend.offer(false)
            dialog.open()
            tryCompare(dialog, "opened", true)
            mouseClick(findChild(dialog.contentItem, "dismissUpdate"))
            tryCompare(dialog, "visible", false)
            compare(backend.count, 1)
            compare(backend.lastAction, "check")
            verify(!dialog.waitOnExit())
            compare(dialog.version, "0.4.0")
        }
        function test_previewOnlyOpensFromHeader() {
            const previous = Qt.application.version
            try {
                const win = createTemporaryObject(preview, root)
                const lobby = findChild(win.contentItem, "updateLobby")
                const badge = findChild(lobby, "appVersion")
                const mock = lobby.session.backend
                tryCompare(lobby, "entrance", 1)
                mouseClick(win.contentItem, 15, 320)
                mouseClick(win.contentItem, 305, 310)
                verify(!lobby.updates.visible)
                compare(mock.count, 0)
                tryCompare(lobby.updates, "version", "0.3.1-dev.25", 6500)
                compare(badge.text, "Обновить")
                mouseClick(win.contentItem, 760, 260)
                mouseClick(findChild(lobby, "join"))
                verify(lobby.session.lastNotice.includes("ссылку"))
                verify(!lobby.updates.visible)
                mouseClick(badge)
                tryCompare(lobby.updates, "opened", true)
                mouseClick(win.contentItem, 15, 320)
                tryCompare(lobby.updates, "visible", false)
                compare(mock.count, 1)
                compare(mock.lastAction, "check")
                mouseClick(badge)
                tryCompare(lobby.updates, "opened", true)
                mouseClick(findChild(lobby.updates.contentItem, "updateAction"))
                tryCompare(lobby.updates, "ready", true, 6000)
                wait(1500)
                verify(lobby.updates.ready)
                compare(mock.lastAction, "download")
            } finally {
                Qt.application.version = previous
            }
        }
        function test_installOnExit() {
            dialog.preferences.downloadUpdates = true
            dialog.preferences.installUpdatesOnExit = true
            verify(dialog.request("check"))
            backend.offer(false)
            compare(backend.lastAction, "download")
            verify(!dialog.request("download"))
            dialog.session.busy = true
            backend.offer(true)
            verify(!dialog.waitOnExit())
            verify(!dialog.request("restart"))
            dialog.session.busy = false
            verify(dialog.waitOnExit())
            verify(dialog.waitOnExit())
            compare(backend.count, 3)
            compare(backend.lastAction, "install")
            backend.update("updates", JSON.stringify({error: "отозвано"}))
            verify(!dialog.ready && !dialog.waitOnExit())
            verify(dialog.session.lastNotice.includes("отозвано"))
        }
        function test_autoCheck() {
            dialog.session.busy = true
            dialog.preferences.checkUpdates = true
            compare(backend.count, 0)
            dialog.session.busy = false
            tryCompare(backend, "lastAction", "check")
            backend.offer(false)
            verify(!dialog.visible)
            compare(dialog.version, "0.4.0")
            compare(dialog.session.lastNotice, "")
            compare(backend.count, 1)
            verify(dialog.request("download"))
            backend.offer(true)
            verify(dialog.session.lastNotice.includes("0.4.0"))
        }
    }
}
