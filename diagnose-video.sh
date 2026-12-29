#!/bin/bash
set -eu -o pipefail
cd "$(dirname "$0")"
umask 077
export JITSI_NATIVE_VIDEO=1 GST_DEBUG_NO_COLOR=1
export GST_DEBUG='rtpjitterbuffer:3,rtpvp8depay:6,vp8dec:5,rtph264depay:5,avdec_h264:4,rtpvp9depay:4,vp9dec:4,rtph265depay:4,avdec_h265:4,rtpbin:5,webrtcbin:5,appsink:3,dtls*:3,opusdec:5,pulsesink:4,appsrc:3,videodecoder:4'
export GST_DEBUG="$GST_DEBUG,videoencoder:6,rtph264pay:5,nvencoder:3,nvh264enc:3,vah264enc:3,pipewiresrc:3"
export G_MESSAGES_DEBUG=libnice NICE_DEBUG=nice
unset GST_DEBUG_FILE
filter_video() {
    LC_ALL=C gawk '
function note(event, delta) {
    counts[event] += delta ? delta : 1
    if (delta || counts[event] <= 4 || counts[event] % 100 == 0 || systime()-last[event] >= 2) {
        last[event]=systime()
        printf "%ds %s #%d\n", systime()-start, event, counts[event]
        fflush()
    }
}
BEGIN {start=systime(); note("start")}
/^video: offered vp9 / {vp9=0}
/^video: offered h264 / {sending=0}
/^video: negotiated (h264|vp8) 1$/ {sending=1}
/^video: h264 compatible level (0|31|40)$/ {note(substr($0,8))}
/^video: incoming pad vp9 1$/ {vp9=1}
vp9 && /videodecoder.*<nvvp9dec[0-9]+> First buffer since flush/ {note("VP9 decoder NVDEC")}
vp9 && /videodecoder.*<vp9dec[0-9]+> First buffer since flush/ {note("VP9 decoder CPU")}
/^video: stalled keyframe request [01]$/ {note(substr($0,8))}
/^video: starting screens [0-9]+$/ {note(substr($0,8))}
/^video: RTCP sequence correction 1$/ {note(substr($0,8))}
/^video: (screen TCP limited [01]|ICE TCP fallback 1)$/ {note(substr($0,8))}
/^video: screen TCP (acked kbps|retransmit percent) [0-9]+$/ {note(substr($0,8),1)}
/^video: (ICE (early failure|allocation timeout)|screen (target kbps|TCP unsent bytes|deferred)|(screen|audio) uplink loss) [0-9]+$/ {note(substr($0,8))}
/^video: screen encoder (nvh264enc|vah264enc|x264enc)$/ {note(substr($0,8))}
sending && /videoencoder.*<screenencoder> received buffer of size/ {note("outgoing screen input")}
sending && /videoencoder.*<screenencoder> finish frame fpn [0-9]+ sync point: [01]/ {
    note("outgoing screen encoded")
    if (/sync point: 1/) note("outgoing screen intra")
}
sending && /rtph264pay.*sending SPS\/PPS before current IDR/ {note("outgoing H264 SPS/PPS")}
/(WARN|ERROR).*(<screenencoder>|pipewiresrc|nvencoder|nvh264enc|vah264enc|rtph264pay)/ {note("outgoing video warning")}
/appsrc.*<desktop> [Dd]ropping/ {note("outgoing screen dropped")}
/^video: (ICE (auto|TURN|TURN UDP|local candidates|mapped candidates|checks after (ack|accept)|checks by timer)|bridge (allowed|TCP connected|address fallback|connect failed|connected)|public bridge addresses|announced screens|mapped screen ssrcs|(negotiated|incoming pad) (vp8|h264|vp9|h265)|offered (h264|vp9|h265)|viewer (download|screen) loss|screen budget percent|colibri urls|requested screens|paused screens|forwarded sources|forwarded screens|incoming pad has ssrc|screen frame|other frame) [0-9]+$/ {note(substr($0,8))}
match($0, /payload map requested for pt [0-9]+|new payload pad [0-9]+|searching pt [0-9]+ in cache/) {note(substr($0,RSTART,RLENGTH))}
match($0, /(ICE connection|Peer connection) state change from [a-z]+\([0-9]+\) to [a-z]+\([0-9]+\)/) {note(substr($0,RSTART,RLENGTH))}
/lost consent/ {note("ICE lost consent")}
/received 403: .Forbidden./ {note("STUN 403")}
/consent for stream.*timed out/ {note("ICE consent timeout")}
/Keepalive STUN-CC REQ to/ {note("ICE keepalive sent")}
/Keepalive for selected pair .* received/ {note("ICE keepalive received")}
/Local selected pair:/ && match(tolower($0), /host|srflx|prflx|relay/) {note("selected " substr(tolower($0),RSTART,RLENGTH))}
/STUN-CC RESP/ {note("STUN response")}
/(WARN|ERROR).*dtls/ {note("DTLS warning")}
/WARN.*webrtcbin.*[Ff][Ee][Cc]/ {note("FEC warning")}
/WARN.*webrtcbin.*ssrc/ {note("ssrc warning")}
/WARN.*webrtcbin.*[Pp]ayload/ {note("payload warning")}
/opusdec.*missing buffer, doing PLC/ {note("audio Opus PLC")}
/opusdec.*not enough for PLC/ {note("audio Opus skipped")}
/pulsesink.*Got underflow/ {note("audio Pulse underflow")}
/pulsesink.*discontinuity, offset/ {note("audio Pulse discontinuity")}
/appsrc.*<pcm> [Dd]ropping/ {note("audio PCM dropped")}
/ERROR.*(audio|pulse|opus|appsrc)/ {note("audio error")}
/^video: (RTP video caps|RTP repair window (320|600|900|1500) ms|audio RTP repair window (120|200) ms|audio decoded PCM|decoded)$/ {note(substr($0,8))}
match($0, /^video: ((audio )?RTP (received|released|lost|late|too late|retransmission requested|frame timestamp)) ([1-9][0-9]*)$/, rtp) {
    note(rtp[1],rtp[4])
}
/rtpvp8depay.*Found the end of the frame/ {note("VP8 frame")}
/rtpvp8depay.*Dropping inter-frame/ {note("missing keyframe")}
/rtpvp8depay.*Processed keyframe/ {note("keyframe")}
/rtpvp8depay.*[Ll]ost/ {note("VP8 packet loss")}
/vp8dec.*[Ee]rror/ {note("VP8 decoder error")}
/(WARN|ERROR).*(rtpbin|webrtcbin|rtpvp[89]depay|vp[89]dec|rtph26[45]depay|avdec_h26[45])/ {note("video warning")}
END {note("end")}'
}
if [[ ${1:-} == --check ]]; then
    printf '%s\n' 'video: announced screens 1' 'video: forwarded screens 1' 'video: secret 123' \
        'video: offered h264 1' 'video: screen encoder nvh264enc' 'video: screen encoder vah264enc' \
        'video: h264 compatible level 31' 'video: h264 compatible level 40 secret' \
        'LOG videoencoder secret:<screenencoder> finish frame fpn 0 sync point: 1' \
        'DEBUG rtph264pay secret sending SPS/PPS before current IDR frame' 'video: negotiated h264 1' \
        'video: screen encoder x264enc' 'video: screen encoder x264enc secret' 'video: screen encoder secret' \
        'LOG videoencoder secret:<screenencoder> received buffer of size 123' \
        'LOG videoencoder secret:<screenencoder> finish frame fpn 1 sync point: 1' \
        'LOG videoencoder secret:<camera> finish frame fpn 2 sync point: 1' \
        'DEBUG rtph264pay secret sending SPS/PPS before current IDR frame' \
        'WARN nvencoder secret:<screenencoder> secret' 'WARN appsrc secret:<desktop> Dropping old item buffer: secret' \
        'video: ICE auto 1' 'video: ICE TURN UDP 1' 'video: ICE TURN 1' 'video: ICE TURN secret 1' \
        'video: bridge TCP connected 1' 'video: bridge address fallback 1' 'video: bridge address secret 1' \
        'video: ICE local candidates 2' 'video: ICE checks after ack 2' 'video: ICE checks by timer 2' \
        'video: ICE checks after accept 4' 'video: ICE checks after accept secret' \
        'video: ICE mapped candidates 1' 'video: ICE mapped candidates secret' \
        'video: negotiated vp9 1' 'video: offered h265 0' 'video: incoming pad h265 1' \
        'videodecoder <nvvp9dec1> First buffer since flush took secret' 'video: incoming pad vp9 1' \
        'videodecoder <nvvp9dec2> First buffer since flush took secret' \
        'videodecoder <vp9dec1> First buffer since flush took secret' \
        'video: stalled keyframe request 1' 'video: stalled keyframe request secret' \
        'video: starting screens 1' 'video: starting screens secret' \
        'video: viewer download loss 4' 'video: viewer screen loss 8' 'video: screen budget percent 35' 'video: viewer screen loss secret' \
        'video: screen uplink loss 7' 'video: audio uplink loss 3' 'video: screen target kbps 300' \
        'video: screen TCP unsent bytes 143633' 'video: screen deferred 7' \
        'video: screen TCP limited 1' 'video: screen TCP limited 0' 'video: screen TCP limited 1 secret' \
        'video: screen TCP acked kbps 235' 'video: screen TCP retransmit percent 15' 'video: ICE TCP fallback 1' \
        'video: screen TCP acked kbps 12 secret' 'video: ICE TCP fallback 1 secret' \
        'video: RTCP sequence correction 1' 'video: RTCP sequence correction 1 secret' \
        'video: screen TCP unsent bytes 123 secret' 'video: screen deferred 1 secret' \
        'video: ICE early failure 2' 'video: ICE allocation timeout 1' 'video: ICE early failure secret' \
        'video: audio uplink loss 9 secret' 'video: screen target kbps 300 secret' \
        'Agent 0xabc : Keepalive STUN-CC REQ to 192.0.2.1, password=secret' \
        'Agent 0xabc : Keepalive for selected pair 0xabc received.' \
        'video: RTP video caps' 'video: RTP repair window 600 ms' \
        'video: RTP repair window 320 ms' 'video: RTP repair window 1500 ms' \
        'video: RTP repair window 900 ms' 'video: RTP received 4' \
        'video: RTP released 3' 'video: RTP released 100' 'video: RTP frame timestamp 2' \
        'video: RTP released secret' 'video: RTP frame timestamp 42 secret' \
        'video: audio RTP received 50' 'video: audio RTP released 49' \
        'video: audio RTP repair window 120 ms' 'video: audio RTP repair window 200 ms' \
        'video: audio RTP repair window 42 ms secret' \
        'video: audio RTP late 1' 'video: audio RTP lost 1' 'video: audio RTP lost secret' \
        'opusdec0 secret missing buffer, doing PLC' 'pulsesink Got underflow secret' \
        'appsrc <pcm> Dropping old item buffer: secret' \
        'video: audio decoded PCM' 'opusdec0 secret not enough for PLC' \
        'rtpvp8depay secret Processed keyframe' 'video: RTP retransmission requested 1' \
        'video: RTP too late 1' 'video: paused screens 1' 'video: paused screens 0' |
        filter_video | gawk '/secret|192\.0\.2\.1|0xabc|#42|0:00:00/{bad=1}
            /audio /{audio++; next} /RTP released /{released=$NF; next} /RTP frame timestamp /{frames=$NF; next}
            /#2/{bad=1} /screens|RTP |RTCP |keyframe|negotiated |offered |incoming pad |viewer |screen (budget|encoder|target|uplink|TCP|deferred) |ICE |bridge /{n++}
            /VP9 decoder NVDEC/{nv++} /VP9 decoder CPU/{cpu++}
            /outgoing /{sent++} /h264 compatible level 31/{level++}
            END{exit bad || n!=51 || sent!=6 || level!=1 || released!="#103" || frames!="#2" || audio!=12 || nv!=1 || cpu!=1}'
    exit
fi
printf '%s\n' 'Диагностика видео записывается в target/video.log'
./target/release/jitsi-native 2>&1 | filter_video | tee target/video.log
