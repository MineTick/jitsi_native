#!/bin/bash
set -eu
cd "$(dirname "$0")"
umask 077
log=target/connection.log
export GST_DEBUG_NO_COLOR=1 GST_DEBUG='webrtc*:6,webrtcbin:7,dtls*:6,nice*:6'
unset GST_DEBUG_FILE
export G_MESSAGES_DEBUG=libnice NICE_DEBUG=nice
set -o pipefail
filter_connection_events() {
LC_ALL=C gawk '
function note(event) {
    count[event]++
    if (count[event] <= 8 || count[event] % 50 == 0) {
        printf "%3ds  %s  #%d\n", systime()-start, event, count[event]
        fflush()
    }
}
BEGIN {start=systime(); note("start")}
BEGIN {if (ENVIRON["JITSI_NATIVE_RELAY"]=="1") note("relay only")}
BEGIN {if (ENVIRON["JITSI_NATIVE_RELAY"]=="udp") note("relay only UDP first")}
match($0, /(ICE (gathering|connection)|Peer connection) state change from [a-z]+\([0-9]+\) to [a-z]+\([0-9]+\)/) {note(substr($0,RSTART,RLENGTH))}
/produced ICE candidate/ && match($0, /typ (host|srflx|prflx|relay)/) {note("local " substr($0,RSTART,RLENGTH))}
/adding ICE candidate/ {note("remote candidate")}
/validating turn server/ {note("TURN configured")}
/Could not (set TURN|parse turn)|Turn server has no host/ {note("TURN configuration failed")}
/Remote selected pair:/ {note("ICE selected pair")}
/Local selected pair:/ && match(tolower($0), /host|srflx|prflx|relay/) {note("selected " substr(tolower($0),RSTART,RLENGTH))}
/received 403: .Forbidden./ {note("STUN 403")}
/Adding new refresh candidate/ {note("TURN allocation")}
/TURN: got response for CreatePermission/ {note("TURN permission response")}
/nicesink.*to be sent/ {note("ICE sending")}
/nicesink.*Failed sending/ {note("ICE send failed")}
/sending [0-9]+ messages to/ {note("ICE sent")}
/lost consent/ {note("ICE lost consent")}
/STUN-CC RESP/ {note("STUN response")}
/Unblocking nicesrc/ {note("ICE receiving")}
/DTLS-SRTP encoder configured/ {note("DTLS configured")}
/dtls.*role=client/ {note("DTLS client")}
/dtls.*role=server/ {note("DTLS server")}
/dtls.*role=/ && match($0, /(read|write) (client hello|server hello|certificate request|client certificate|server certificate|certificate verify|client key exchange|server key exchange|finished|change cipher spec)/) {note("DTLS " substr($0,RSTART,RLENGTH))}
/dtls.*BIO: writing/ && match($0, /writing [0-9]+/) {note("DTLS " substr($0,RSTART,RLENGTH))}
/dtls.*process start: role=/ && match($0, /:0\/[0-9]+\)/) {note("DTLS received " substr($0,RSTART+3,RLENGTH-4))}
/pushing dtls packet/ {note("DTLS incoming")}
/dtls.*handle timeout returned/ {note("DTLS timeout")}
/Peer certificate received|Received peer certificate/ {note("DTLS peer certificate")}
/handshake just completed/ {note("DTLS connected")}
/Received dtls-enc key info from/ {note("SRTP keys ready")}
/WARN.*dtls|ERROR.*dtls/ {note("DTLS warning or error")}
/pushing rtp packet/ {note("RTP incoming")}
END {note("end")}
'
}

if [[ ${1:-} == --check ]]; then
    JITSI_NATIVE_RELAY=udp filter_connection_events <<'LOG' | gawk '/secret|192\.0\.2\.1|0xabc/{fail=1} /completed\(3\)|DTLS received 1198|DTLS connected|relay only UDP first/{n++} END{exit fail || n != 4}'
validating turn server, turns://name:secret@192.0.2.1:443
ICE connection state change from checking(1) to completed(3)
dtlsconnection process start: role=client buf=(0xabc:0/1198)
Received peer certificate PEM: secret
handshake just completed successfully, exporting keys
LOG
    exit 0
fi

printf 'Диагностика подключения - %s/%s\n' "$PWD" "$log"
./target/release/jitsi-native 2>&1 | filter_connection_events | tee "$log"
