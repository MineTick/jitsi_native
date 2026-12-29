#!/bin/bash
set -eu -o pipefail
cd "$(dirname "$0")"
umask 077
if [[ ${1:-} == --live ]]; then
    {
        pactl -f json list sink-inputs | jq -c '.[] | select(.properties["application.process.binary"] == "jitsi-native") | {sample_specification, buffer_latency_usec, sink_latency_usec, levels: [.volume[].value_percent]}'
        pw-top -b -n 25 | LC_ALL=C gawk '
        /QUANT.*RATE/ {tick++; next}
        $1=="R" && (tolower($0) ~ /jitsi|rodecaster|gst-stream/ || /alsa_output/) {
            sub(/^[^0-9]*/, "", $2)
            print tick, ($0 ~ /alsa_output/ ? "sink" : "stream"), $2, $3, $4, $5, $6, $7, $8, $9
            fflush()
        }'
    } | tee target/audio-live.log
    exit
fi
export GST_DEBUG_NO_COLOR=1 GST_DEBUG='default:4,rtpjitterbuffer:5,audiodecoder:5,audiobasesink:6,pulsesink:4,opusdec:5,appsrc:5,audioaggregator:5,autoaudiosink:5,webrtcbin:4'
unset GST_DEBUG_FILE
export G_MESSAGES_DEBUG=libnice NICE_DEBUG=nice
filter_audio() {
    LC_ALL=C gawk '
function event(name) {
    if (++counts[name] <= 6 || counts[name] % 50 == 0 || systime()-last[name] >= 2) {
        last[name]=systime()
        printf "%ds %s #%d\n", systime()-start, name, counts[name]
        fflush()
    }
}
BEGIN {start=systime(); event("start")}
match($0, /<rtpjitterbuffer[0-9]+>/) {
    buffer=substr($0,RSTART,RLENGTH)
    if (/got caps.*media=\(string\)audio|got caps.*encoding-name=\(string\)OPUS/) audio[buffer]=1
    if (audio[buffer]) {
        if (/Received packet #/) event("RTP received")
        if (/Pushing buffer [0-9]/) event("RTP released")
        if (/Packet[s]? #.* lost/) event("RTP lost")
        if (/too late as/) event("RTP late")
        if (/resetting.*buffer|reset jitterbuffer/) event("RTP reset")
    }
}
/webrtcbin.*ICE connection state change.*to disconnected/ {event("ICE disconnected")}
/webrtcbin.*ICE connection state change.*to failed/ {event("ICE failed")}
/webrtcbin.*ICE connection state change.*to (connected|completed)/ {event("ICE connected")}
/received 403: .Forbidden./ {event("STUN 403")}
/lost consent/ {event("ICE lost consent")}
/consent for stream.*timed out/ {event("ICE consent timeout")}
/Keepalive STUN-CC REQ/ {event("ICE keepalive")}
/Local selected pair:/ {
    if (tolower($0) ~ /relay/) event("ICE selected relay")
    else event("ICE selected non-relay")
}
/appsrc.*<pcm> starting/ {event("playback started")}
/appsrc.*<pcm> stopping/ {event("playback stopped")}
/appsrc.*<pcm> queueing buffer/ {event("decoded PCM")}
/appsrc.*<pcm> [Dd]ropping/ {event("PCM dropped")}
/<audiomixer[0-9]+:sink_[0-9]+> Dropped (buffer|[0-9]+ samples)/ {event("mixer dropped")}
/<audiomixer[0-9]+:sink_[0-9]+> Have discont/ {event("mixer discontinuity")}
/autoaudiosink.*fake/ {event("fallback sink")}
/ERROR.*(audio|pulse|opus|appsrc)/ {event("audio error")}
/opusdec.*missing buffer, doing PLC/ {event("Opus PLC")}
/Ignoring sub-frame Opus gap/ {event("Opus tiny gap filtered")}
/opusdec.*not enough for PLC/ {event("Opus skipped")}
/opusdec.*base_ts resync/ {event("Opus resync")}
/opusdec.*handling discont/ {event("Opus discontinuity")}
/pulsesink.*Got underflow/ {event("Pulse underflow")}
/pulsesink.*discontinuity, offset/ {event("Pulse discontinuity")}
/audiobasesink.*correct clock skew/ {event("clock correction")}
/Unexpected discontinuity in audio/ {event("resync output")}
/audiobasesink.*final timestamps/ {event("output")}
/WARN.*(audiobasesink|pulsesink|opusdec)/ {event("audio warning")}
END {event("end")}
'
}
if [[ ${1:-} == --check ]]; then
    printf '%s\n' 'opusdec0 secret base_ts resync' 'pulsesink Got underflow' 'appsrc <pcm> queueing buffer secret' \
        '<rtpjitterbuffer0> got caps application/x-rtp, media=(string)audio' '<rtpjitterbuffer0> Received packet #41' \
        '<rtpjitterbuffer0> Pushing buffer 41' '<rtpjitterbuffer0> Packet #42 lost' '<rtpjitterbuffer1> Received packet #42' \
        'secret Ignoring sub-frame Opus gap' 'opusdec not enough for PLC' \
        'appsrc <pcm> Dropping old item buffer: secret' '<audiomixer0:sink_0> Dropped buffer of 960 samples' \
        '<audiomixer1:sink_0> Dropped 240 samples at running time' \
        'secret Keepalive STUN-CC REQ password=secret' "received 403: 'Forbidden' secret" \
        'Local selected pair: secret relay' 'secret lost consent' |
        filter_audio | gawk '/secret|42 lost/{bad=1} /resync|underflow|RTP |decoded PCM|tiny gap filtered|Opus skipped|PCM dropped|mixer dropped|ICE |STUN 403/{n++} END{exit bad || n!=15}'
    exit
fi
printf '%s\n' 'Диагностика звука записывается в target/audio.log'
./target/release/jitsi-native 2>&1 | filter_audio >target/audio.log
