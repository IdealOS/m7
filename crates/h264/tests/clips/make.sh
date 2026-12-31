#!/bin/sh
# Make the test clips here again, from ffmpeg's test pattern. Beside each NAME.h264:
# - NAME.frames: which picture, counted as they're decoded, is shown first, second and
#   so on, as ffprobe has it.
# - NAME.slices: a line for each slice, as ffmpeg reads its header: its kind (0 P, 1 B,
#   2 I), first macroblock, frame number, quantizer's difference, and the bit its data
#   starts at.
# Needs ffmpeg with libx264, and a Mac for apple.h264.
set -eu
cd "$(dirname "$0")"
x264() { # NAME SIZE FRAMES PIXELS PARAMS FILTER
	ffmpeg -hide_banner -loglevel error -y -f lavfi -i "testsrc2=s=${2}:r=24$6" -frames:v "$3" -pix_fmt "$4" \
		-c:v libx264 -preset slow -x264-params "log-level=none:threads=1:$5" -f h264 "$1.h264"
}
# B pyramid, starts that aren't IDR pictures with pictures that lead up to them,
# weighted prediction (for the fade), references forgotten and reordered by command.
x264 pyramid 176x144 60 yuv420p "keyint=20:min-keyint=20:open-gop=1:bframes=4:b-adapt=0:b-pyramid=normal:ref=5:weightp=2:weightb=1:scenecut=0:crf=42" ,fade=out:4:30
# Weights worked out from the order, direct from another picture, four slices.
x264 slices 192x112 30 yuv420p "keyint=15:bframes=3:b-pyramid=strict:ref=3:slices=4:direct=temporal:cqm=jvt:crf=42:aud=1:nal-hrd=vbr:vbv-maxrate=300:vbv-bufsize=300:colorprim=bt709:transfer=bt709:colormatrix=bt709:fullrange=on" ""
# As simple as it gets: no B frames, so shown as decoded, and a size to be cropped.
x264 simple 130x98 40 yuv420p "keyint=infinite:bframes=0:ref=1:cabac=0:8x8dct=0:weightp=0:crf=44" ""
# Lines of two fields mixed block by block, and sixteen frames kept.
x264 mixed 176x128 40 yuv420p "keyint=48:tff=1:bframes=3:b-pyramid=normal:ref=16:crf=44" ""
# 10-bit 4:2:2, scaling lists of its own, the numbers wrapping.
x264 ten 176x144 80 yuv422p10le "keyint=infinite:bframes=2:ref=4:crf=50:cqm4i=6,13,20,28,14,21,29,32,22,30,33,37,31,34,38,42:cqm8p=$(seq -s, 9 72 | sed 's/,$//')" ""
[ "$(uname)" != Darwin ] || ffmpeg -hide_banner -loglevel error -y -f lavfi -i testsrc2=s=320x240:r=24 -frames:v 36 \
	-c:v h264_videotoolbox -b:v 100k -bf 2 -g 18 -f h264 apple.h264
for f in *.h264; do
	{ ffprobe -v error -show_packets -show_entries packet=pos -of csv=p=0 "$f"; echo; ffprobe -v error -show_frames -show_entries frame=pkt_pos -of csv=p=0 "$f"; } |
		awk -F, '$0 == "" { shown = 1; next } !shown { at[$1 + 0] = n++; next } { print at[$1 + 0] }' >"${f%.h264}.frames"
	ffmpeg -hide_banner -i "$f" -c copy -bsf:v trace_headers -f null - 2>&1 |
		awk 'function done() { if (slice) print v["slice_type"] % 5, v["first_mb_in_slice"], v["frame_num"], v["slice_qp_delta"], end; slice = 0 }
			!/trace_headers/ { next }
			$4 !~ /^[0-9]+$/ { done(); slice = /Slice Header/; next }
			slice && $5 !~ /alignment/ { v[$5] = $NF; end = $4 + length($6) }
			END { done() }' >"${f%.h264}.slices"
done
