#!/bin/sh
# Make the test clips here again, from ffmpeg's test pattern. Each NAME.h265 has a
# NAME.frames: which picture, counted as they're decoded, is shown first, second and
# so on, as ffprobe has it. Needs ffmpeg with libx265, and a Mac for apple.h265.
set -eu
cd "$(dirname "$0")"
x265() { # NAME SIZE FRAMES PIXELS PRESET PARAMS FILTER
	ffmpeg -hide_banner -loglevel error -y -f lavfi -i "testsrc2=s=${2}:r=24$7" -frames:v "$3" -pix_fmt "$4" \
		-c:v libx265 -preset "$5" -x265-params "log-level=none:info=0:$6" -f hevc "$1.h265"
}
# B pyramid, random access points with leading pictures, weighted prediction (for
# the fade).
x265 pyramid 176x144 40 yuv420p slow "keyint=16:min-keyint=16:open-gop=1:bframes=4:b-pyramid=1:ref=4:weightp=1:weightb=1:scenecut=0:crf=40" ,fade=out:4:30
# 10-bit, two slices a picture, a part for each row of blocks, scaling lists, buffering
# details, colours.
x265 ten-slices 192x112 24 yuv420p10le medium "keyint=12:bframes=2:slices=2:wpp=1:scaling-list=default:ctu=32:crf=40:hrd=1:vbv-maxrate=300:vbv-bufsize=300:aud=1:repeat-headers=1:colorprim=bt709:transfer=bt709:colormatrix=bt709" ""
x265 layers 176x144 24 yuv420p medium "keyint=48:bframes=3:temporal-layers=3:ref=3:crf=42:open-gop=0:ctu=16" ""
# A size that has to be cropped, no B frames.
x265 odd 130x98 12 yuv420p fast "keyint=5:bframes=0:crf=42:rect=1:amp=1:tskip=1:strong-intra-smoothing=0" ""
[ "$(uname)" != Darwin ] || ffmpeg -hide_banner -loglevel error -y -f lavfi -i testsrc2=s=320x240:r=24 -frames:v 24 \
	-c:v hevc_videotoolbox -b:v 100k -bf 2 -f hevc apple.h265
for f in *.h265; do
	{ ffprobe -v error -show_packets -show_entries packet=pos -of csv=p=0 "$f"; echo; ffprobe -v error -show_frames -show_entries frame=pkt_pos -of csv=p=0 "$f"; } |
		awk -F, '$0 == "" { shown = 1; next } !shown { at[$1 + 0] = n++; next } { print at[$1 + 0] }' >"${f%.h265}.frames"
done
