import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

QQC2.Dialog {
    id: root
    property bool busy: false
    property string error: ""

    readonly property var kinds: ["gmail", "outlook", "proton", "imap"]
    readonly property string kind: kinds[provider.currentIndex]
    readonly property bool microsoft: kind === "outlook"
    // Lorikeet has its own ID; some workplaces only accept one they made themselves.
    readonly property bool ready: Mail.settings.microsoftReady === true
    readonly property bool asksId: microsoft && (!ready || ownApp.checked)
    readonly property var missing: {
        const out = []
        if (microsoft) {
            if (asksId && !/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(appId.text.trim())) out.push(qsTr("an application ID like 1a2b3c4d-1a2b-1a2b-1a2b-1a2b3c4d5e6f"))
            return out
        }
        if (!/^\S+@\S+$/.test(address.text.trim())) out.push(qsTr("a full email address"))
        if (password.text === "") out.push(secret)
        if (kind === "imap" && !incoming.text.trim()) out.push(qsTr("the incoming server"))
        if (kind === "imap" && !outgoing.text.trim()) out.push(qsTr("the outgoing server"))
        return out
    }
    readonly property bool filled: missing.length === 0
    readonly property bool started: microsoft ? appId.text !== "" : password.text !== "" || !again && address.text !== ""
    readonly property string secret: kind === "gmail" ? qsTr("the app password") : kind === "proton" ? qsTr("the Bridge password") : qsTr("the password")
    property string expected: "" // the account being reconnected
    readonly property bool again: expected !== ""
    property bool waiting: false // for the browser
    property string page: ""     // the Microsoft page, in case it gets closed
    property double attempt: 0

    function show(email) {
        const old = Mail.accounts.find(a => a.email === email)
        const s = old?.kind === "imap" ? old.servers : null
        provider.currentIndex = old ? kinds.indexOf(old.kind) : 0
        person.text = old?.name ?? Mail.accounts.find(a => a.name)?.name ?? ""
        address.text = email
        expected = email
        appId.text = Mail.settings.microsoftAppId ?? ""
        ownApp.checked = appId.text !== ""
        password.text = ""
        incoming.text = s?.host ?? ""
        outgoing.text = s?.smtpHost ?? ""
        login.text = s?.login ?? ""
        inPort.text = s?.port ?? ""
        outPort.text = s?.smtpPort ?? ""
        inSafety.currentIndex = s?.starttls ? 1 : 0
        outSafety.currentIndex = s?.smtpStarttls ? 1 : 0
        details.checked = !!s && (s.login !== "" || s.port !== 993 || ![465, 587].includes(s.smtpPort))
        error = ""
        busy = false
        open()
        if (microsoft) (asksId ? appId : person).forceActiveFocus(); else if (email) password.forceActiveFocus(); else address.forceActiveFocus()
    }
    function finish(q) {
        const n = attempt
        Mail.call("add_account", Object.assign({kind: kind, name: person.text, attempt: n}, q), (r, e) => {
            if (n !== attempt) return // cancelled
            busy = false
            waiting = false
            error = e ?? ""
            if (!error) { password.text = ""; close() }
        })
    }
    function submit() {
        if (busy || !filled) return
        busy = true
        error = ""
        const n = attempt = Date.now()
        if (microsoft) {
            const own = asksId ? appId.text.trim().toLowerCase() : ""
            Mail.call("microsoft_start", {clientId: own, email: expected}, (r, e) => {
                if (n !== attempt) return
                if (e) { busy = false; error = e; return }
                waiting = true
                page = r.url
                Mail.saveSettings({microsoftAppId: own})
                finish({email: expected})
                Mail.openLink(page)
            })
            return
        }
        const q = {email: address.text, password: password.text}
        if (kind === "imap") {
            Object.assign(q, {host: incoming.text, smtpHost: outgoing.text, login: login.text, starttls: inSafety.currentIndex === 1, smtpStarttls: outSafety.currentIndex === 1})
            if (inPort.text) q.port = Number(inPort.text)
            if (outPort.text) q.smtpPort = Number(outPort.text)
        }
        finish(q)
    }
    onClosed: {
        if (busy) Mail.call("cancel_sign_in", {attempt: attempt})
        if (busy && microsoft) Mail.call("microsoft_cancel")
        attempt = 0
        password.text = ""
        waiting = false
        busy = false
    }

    anchors.centerIn: parent
    width: Math.min(parent.width - 60, 480)
    height: Math.min(parent.height - 40, implicitHeight)
    modal: true
    // A click beside the window must not throw away a password or a sign-in that's under way.
    closePolicy: QQC2.Popup.CloseOnEscape
    title: again ? qsTr("Sign in again") : qsTr("Add an email account")

    component Name: QQC2.Label { Layout.fillWidth: true; Layout.bottomMargin: -Kirigami.Units.smallSpacing; elide: Text.ElideRight }
    component Note: QQC2.Label { Layout.fillWidth: true; wrapMode: Text.Wrap; font: Kirigami.Theme.smallFont; opacity: 0.75 }
    component Box: TextBox {
        Layout.fillWidth: true
        enabled: !root.busy
        onAccepted: root.submit()
        onActiveFocusChanged: if (activeFocus) {
            const y = mapToItem(form, 0, 0).y, f = scroll.contentItem
            f.contentY = Math.max(0, Math.min(Math.max(f.contentY, y + height + 8 - f.height), y - Kirigami.Units.gridUnit * 2))
        }
    }
    component Port: Box { Layout.fillWidth: false; Layout.preferredWidth: Kirigami.Units.gridUnit * 4; validator: IntValidator { bottom: 1; top: 65535 } inputMethodHints: Qt.ImhDigitsOnly }
    component Safety: QQC2.ComboBox {
        property string label
        Layout.fillWidth: true
        enabled: !root.busy
        model: ["SSL/TLS", "STARTTLS"]
        Accessible.name: label + ", " + displayText
    }

    contentItem: QQC2.ScrollView {
        id: scroll
        padding: 0
        implicitHeight: form.implicitHeight
        contentWidth: availableWidth
        contentHeight: form.implicitHeight
        QQC2.ScrollBar.horizontal.policy: QQC2.ScrollBar.AlwaysOff
        ColumnLayout {
            id: form
            x: Kirigami.Units.gridUnit
            width: scroll.availableWidth - 2 * x
            spacing: Kirigami.Units.largeSpacing
            QQC2.Label { Layout.fillWidth: true; visible: root.again; text: root.expected; font.bold: true; elide: Text.ElideMiddle }
            QQC2.ComboBox {
                id: provider
                objectName: "provider"
                Layout.fillWidth: true
                visible: !root.again
                enabled: !root.busy
                model: [qsTr("Gmail"), qsTr("Outlook, Hotmail or Microsoft 365"), qsTr("Proton Mail (through Bridge)"), qsTr("Other (IMAP)")]
                onCurrentIndexChanged: root.error = ""
                Accessible.name: qsTr("Email provider") + ", " + displayText
            }
            QQC2.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                visible: !root.waiting
                text: root.kind === "gmail" ? qsTr("Use a Google app password: a 16-letter code just for this app. It has no expiry date, so you shouldn't be asked again unless you change your Google password or remove it.\n\nGoogle needs 2-Step Verification turned on before you can create one.")
                    : root.kind === "proton" ? qsTr("Proton Mail Bridge has to be running. Open it, choose your account, and copy the password it shows under Mailbox details.")
                    : root.microsoft ? qsTr("Sign in on Microsoft's own page in your browser. Microsoft doesn't accept app passwords for mail any more. The sign-in renews itself, so you shouldn't be asked again unless you change your password or remove access.")
                    : qsTr("Your provider's help page lists its IMAP and SMTP servers.")
            }
            QQC2.Button {
                visible: root.kind === "gmail"
                icon.name: "internet-services"
                text: qsTr("Create an app password")
                onClicked: Mail.openLink("https://myaccount.google.com/apppasswords")
            }

            // ---- waiting for the browser
            RowLayout {
                visible: root.waiting
                spacing: Kirigami.Units.largeSpacing
                QQC2.BusyIndicator { running: root.waiting; Accessible.ignored: true }
                QQC2.Label { Layout.fillWidth: true; wrapMode: Text.Wrap; text: qsTr("Finish signing in on the Microsoft page in your browser. This window continues by itself.") }
            }
            QQC2.Button {
                visible: root.waiting
                icon.name: "internet-services"
                text: qsTr("Open the page again")
                onClicked: Mail.openLink(root.page)
            }

            QQC2.CheckBox {
                id: ownApp
                objectName: "ownApp"
                visible: root.microsoft && root.ready
                enabled: !root.busy
                text: qsTr("Use my own application ID (some workplaces need this)")
            }
            Name { visible: root.asksId; text: root.ready ? appId.label : qsTr("Application (client) ID, needed once") }
            RowLayout {
                visible: root.asksId
                Box { id: appId; objectName: "appId"; label: qsTr("Application (client) ID"); placeholderText: "00000000-0000-0000-0000-000000000000" }
                QQC2.Button {
                    icon.name: "internet-services"
                    text: qsTr("Get one")
                    Accessible.name: qsTr("Get an application ID")
                    onClicked: Mail.openLink("https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/CreateApplicationBlade")
                }
            }
            Note {
                visible: root.asksId && !Mail.settings.microsoftAppId
                text: qsTr("1. Allow personal Microsoft accounts.\n2. For the redirect address, choose \"Public client/native\".\n    Enter http://localhost there.\n3. Register, then copy the Application (client) ID here.")
            }

            Name { text: person.label }
            Box { id: person; label: qsTr("Your name, as others see it") }
            Name { visible: address.visible; text: address.label }
            Box {
                id: address
                objectName: "address"
                label: qsTr("Email address")
                visible: !root.microsoft && !root.again
                inputMethodHints: Qt.ImhEmailCharactersOnly
                onAccepted: if (!root.filled) password.forceActiveFocus()
            }
            Name { visible: password.visible; text: password.label }
            Box {
                id: password
                objectName: "password"
                label: root.kind === "gmail" ? qsTr("App password") : root.kind === "proton" ? qsTr("Bridge password") : qsTr("Password")
                visible: !root.microsoft
                echoMode: TextInput.Password
            }

            // ---- servers, for everyone else
            GridLayout {
                Layout.fillWidth: true
                visible: root.kind === "imap"
                columns: 2
                uniformCellWidths: true
                Name { Layout.bottomMargin: 0; text: qsTr("Incoming (IMAP)") }
                Name { Layout.bottomMargin: 0; text: qsTr("Outgoing (SMTP)") }
                Box { id: incoming; objectName: "incoming"; label: qsTr("Incoming server"); placeholderText: "imap.example.com" }
                Box { id: outgoing; objectName: "outgoing"; label: qsTr("Outgoing server"); placeholderText: "smtp.example.com" }
            }
            QQC2.CheckBox {
                id: details
                objectName: "details"
                visible: root.kind === "imap"
                enabled: !root.busy
                text: qsTr("My provider gives a port, security type or user name")
                onToggled: if (!checked) { login.text = inPort.text = outPort.text = ""; inSafety.currentIndex = outSafety.currentIndex = 0 }
            }
            GridLayout {
                Layout.fillWidth: true
                visible: details.visible && details.checked
                columns: 2
                uniformCellWidths: true
                Name { Layout.bottomMargin: 0; text: qsTr("Incoming security and port") }
                Name { Layout.bottomMargin: 0; text: qsTr("Outgoing security and port") }
                RowLayout {
                    Safety { id: inSafety; label: qsTr("Incoming security"); onActivated: inPort.text = "" }
                    Port { id: inPort; label: qsTr("Incoming port"); placeholderText: inSafety.currentIndex ? "143" : "993" }
                }
                RowLayout {
                    Safety { id: outSafety; label: qsTr("Outgoing security"); onActivated: outPort.text = "" }
                    Port { id: outPort; label: qsTr("Outgoing port"); placeholderText: outSafety.currentIndex ? "587" : "465" }
                }
            }
            Name { visible: login.visible; text: login.label }
            Box { id: login; objectName: "login"; visible: details.visible && details.checked; label: qsTr("User name, if it isn't your email address") }
            Note { text: root.microsoft ? qsTr("The sign-in is kept in your KDE wallet. Lorikeet never sees your password.") : qsTr("The password is kept in your KDE wallet.") }
        }
    }
    // What's wrong or missing stays beside the button it's about, however long the form is.
    footer: ColumnLayout {
        spacing: 0
        RowLayout {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.largeSpacing
            Layout.leftMargin: Kirigami.Units.gridUnit
            Layout.rightMargin: Kirigami.Units.gridUnit
            Layout.bottomMargin: 0
            visible: root.error !== "" || root.started && !root.filled
            Kirigami.Icon { visible: root.error !== ""; Layout.alignment: Qt.AlignTop; implicitWidth: Kirigami.Units.iconSizes.small; implicitHeight: implicitWidth; source: "dialog-error-symbolic"; color: Kirigami.Theme.negativeTextColor }
            QQC2.Label {
                id: trouble
                objectName: "trouble"
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                color: root.error !== "" ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.textColor
                text: root.error || qsTr("Still needed: %1.").arg(root.missing.join(", "))
            }
        }
        QQC2.DialogButtonBox {
            Layout.fillWidth: true
            QQC2.BusyIndicator { visible: root.busy && !root.waiting; running: visible; implicitHeight: Kirigami.Units.iconSizes.medium; implicitWidth: implicitHeight; Accessible.ignored: true }
            MainButton {
                objectName: "signInButton"
                text: root.waiting ? qsTr("Waiting for the browser…") : root.busy ? qsTr("Signing in…") : root.microsoft ? qsTr("Sign in with Microsoft") : qsTr("Sign in")
                enabled: !root.busy && root.filled
                onClicked: root.submit()
            }
            QQC2.Button { text: qsTr("Cancel"); onClicked: root.close() }
        }
    }
    onErrorChanged: if (error) trouble.Accessible.announce(error)
}
