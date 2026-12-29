import argparse
import filecmp
import json
import os
import re
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

RAW = "-f rawvideo -pix_fmt yuv420p -s 1600x900 -r 30"
CBR = "-b:v 1850k -minrate 1850k -maxrate 1850k"
NVENC = "-preset p4 -delay 0 -zerolatency 1"
VP9 = (
    "-c:v libvpx-vp9 -deadline realtime -row-mt 1 "
    "-tile-columns 1 -lag-in-frames 0 -tune-content screen"
)
AV1 = (
    "-c:v libaom-av1 -usage realtime -lag-in-frames 0 "
    "-row-mt 1 -tile-columns 1 -aom-params tune-content=screen"
)


def ffmpeg(work: Path, *args: str) -> str:
    result = subprocess.run(
        ["ffmpeg", "-y", "-nostdin", "-hide_banner", "-nostats", "-xerror",
         "-filter_threads", "1", "-filter_complex_threads", "1", *args],
        cwd=work, capture_output=True, text=True, timeout=90, check=True,
    )
    return result.stderr


def render(work: Path) -> None:
    text = "".join(
        f"{i:04}    let width = profile({360 + i * 7}).height * {1 + i % 9};"
        f"    // 1920 x 1080    |    {i * i:06}    fn send_frame(data: &[u8])"
        f" -> Result<(), Error>    |    {3781 * i:08}\n"
        for i in range(180)
    )
    (work / "text").write_text(text)
    ffmpeg(
        work, "-f", "lavfi", "-i", "color=0x192036:s=1600x3000:r=30:d=0.033",
        "-f", "lavfi", "-i", "testsrc2=s=480x270:r=30", "-filter_complex",
        "[0:v]drawtext=font='DejaVu Sans Mono':textfile=text:expansion=none:"
        "fontsize=17:line_spacing=6:fontcolor=0xcfdbee:x=12,"
        "loop=loop=-1:size=1,crop=1600:900:0:8*n[desktop];"
        "[desktop][1:v]overlay=x=540+500*sin(t):y=300+270*cos(t)",
        "-frames:v", "180", *RAW.split(), "source.yuv",
    )
    if (work / "source.yuv").stat().st_size != 180 * 1600 * 900 * 3 // 2:
        raise RuntimeError("Incomplete source")


def measure(work: Path, name: str, options: str) -> None:
    try:
        log = ffmpeg(
            work, "-benchmark", *RAW.split(), "-i", "source.yuv",
            "-threads", "3", "-g", "120", "-bf", "0", *options.split(),
            "stream.mkv",
        )
    except subprocess.CalledProcessError as error:
        reason = next(
            (line for line in error.stderr.splitlines()
             if re.search("error|unknown|cannot|not supported", line, re.I)),
            f"exit {error.returncode}",
        )
        print(f"{name:<22} {reason}")
        return
    seconds = float(re.search(r"rtime=([0-9.]+)s", log)[1])
    info = json.loads(subprocess.check_output(
        ["ffprobe", "-v", "error", "-show_entries",
         "packet=size:stream=profile", "-of", "json", "stream.mkv"],
        cwd=work, timeout=30,
    ))
    profile = info["streams"][0].get("profile", "?")
    kbps = sum(int(p["size"]) for p in info["packets"]) * 8 / 6000
    # Raw planes avoid implicit color matrix conversions
    ffmpeg(
        work, "-threads", "3", "-i", "stream.mkv", "-fps_mode", "passthrough",
        "-pix_fmt", "yuv420p", "-f", "rawvideo", "decoded.yuv",
    )
    source, decoded = work / "source.yuv", work / "decoded.yuv"
    if source.stat().st_size != decoded.stat().st_size:
        raise RuntimeError(f"{name} did not return 180 frames")
    filecmp.clear_cache()
    if filecmp.cmp(source, decoded, shallow=False):
        quality = "exact"
    else:
        stats = ffmpeg(
            work, *RAW.split(), "-i", "source.yuv", *RAW.split(),
            "-i", "decoded.yuv", "-lavfi", "ssim", "-f", "null", "-",
        )
        quality = re.search(r"All:([0-9.]+)", stats)[1]
    fps = 180 / seconds
    print(f"{name:<22} {fps:7.1f} {kbps:8.0f} {quality:>9}  {profile}")


def nvenc(work: Path) -> None:
    raw = "-f rawvideo -pix_fmt yuv420p -s 1280x720 -r 30".split()
    text = "".join(
        f"{i:04}    let width = profile({360 + i * 7:04}).height * {1 + i % 9}"
        f"     // 1280 x 720    |   {i * i:06}    fn send_frame(data: &[u8])"
        " -> Result<(), Error>\n"
        for i in range(130)
    )
    (work / "text").write_text(text)
    ffmpeg(
        work, "-f", "lavfi", "-i", "color=0x192036:s=1280x2000:r=30:d=0.033",
        "-f", "lavfi", "-i", "testsrc2=s=384x216:r=30", "-filter_complex",
        "[0:v]drawtext=font='DejaVu Sans Mono':textfile=text:expansion=none:"
        "fontsize=16:line_spacing=5:fontcolor=0xcfdbee:x=12,"
        "loop=loop=-1:size=1,crop=1280:720:0:8*n[desktop];"
        "[desktop][1:v]overlay=x=420+360*sin(t):y=240+180*cos(t)",
        "-frames:v", "120", *raw, "scroll.yuv",
    )
    for vbv in (0, 600):
        pipeline = (
            "gst-launch-1.0 -q filesrc location=scroll.yuv ! rawvideoparse "
            "format=i420 width=1280 height=720 framerate=30/1 ! videoconvert "
            "! video/x-raw,format=NV12 ! nvh264enc preset=p5 tune=low-latency "
            "rc-mode=cbr zerolatency=true gop-size=120 bitrate=3000 "
            f"vbv-buffer-size={vbv} ! video/x-h264,profile=constrained-"
            "baseline,stream-format=byte-stream,alignment=au ! filesink "
            "location=scroll.h264"
        )
        subprocess.run(pipeline.split(), cwd=work, timeout=60, check=True)
        sizes = subprocess.check_output(
            ["ffprobe", "-v", "error", "-show_entries", "packet=size",
             "-of", "csv=p=0", "scroll.h264"], cwd=work, timeout=30,
        )
        frames = sorted(map(int, sizes.split()))
        if len(frames) != 120:
            raise RuntimeError(f"Expected 120 frames, got {len(frames)}")
        log = ffmpeg(
            work, "-threads", "2", *raw, "-i", "scroll.yuv", "-threads", "2",
            "-r", "30", "-i", "scroll.h264", "-lavfi", "ssim", "-f", "null",
            "-",
        )
        quality = re.search(r"All:([0-9.]+)", log)[1]
        print(f"VBV {vbv:3} kbit  120 frames  p50/p95/max "
              f"{frames[59]}/{frames[113]}/{frames[-1]} B  SSIM {quality}")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--nvenc", action="store_true")
    args = parser.parse_args()
    os.nice(15)
    with TemporaryDirectory(prefix="jitsi-encoders-") as directory:
        work = Path(directory)
        if args.nvenc:
            nvenc(work)
            return
        render(work)
        print(f"{'encoder':<22} {'fps':>7} {'kbit/s':>8} {'SSIM':>9}  profile")
        for codec in ("h264", "hevc", "av1"):
            base = f"-c:v {codec}_nvenc {NVENC}"
            profile = " -profile:v baseline" if codec == "h264" else ""
            measure(work, codec + "_nvenc",
                    base + " -tune ull -rc cbr -b:v 1850k -bufsize 648k"
                    + profile)
            measure(work, codec + "_nvenc-lossless",
                    base + " -tune lossless -rc constqp -qp 0")
        measure(work, "VP8-libvpx",
                f"-c:v libvpx {CBR} -bufsize 3700k -deadline realtime "
                "-cpu-used 6 -lag-in-frames 0 -qmin 28 -static-thresh 100 "
                "-ts-parameters ts_number_layers=2:ts_target_bitrate="
                "1110,1850:ts_rate_decimator=2,1:ts_periodicity=2:"
                "ts_layer_id=0,1:ts_layering_mode=2")
        measure(work, "H264-x264",
                f"-c:v libx264 {CBR} -bufsize 648k -profile:v baseline "
                "-preset veryfast -tune zerolatency -qmin 20")
        measure(work, "VP9-libvpx", f"{VP9} -cpu-used 7 {CBR} -bufsize 3700k")
        measure(work, "AV1-libaom", f"{AV1} -cpu-used 8 {CBR} -bufsize 3700k")
        measure(work, "AV1-SVT-8",
                "-c:v libsvtav1 -b:v 1850k -preset 8 -svtav1-params "
                "pred-struct=1:lookahead=0:rc=2:rtc=1:lp=1:scm=1")
        measure(work, "x264-lossless",
                "-c:v libx264 -preset slow -tune zerolatency -qp 0")
        measure(work, "VP9-lossless", f"{VP9} -cpu-used 5 -b:v 0 -lossless 1")
        measure(work, "AV1-lossless",
                f"{AV1}:lossless=1 -cpu-used 6 -b:v 0 -crf 0")


if __name__ == "__main__":
    main()
