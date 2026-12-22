#!/usr/bin/env bash
# Deterministic textured JPEG and PNG fixtures. Titles are baked into the artwork.
set -euo pipefail
out=${1:?output directory}
mkdir -p "$out"
cd "$out"
export MAGICK_THREAD_LIMIT=1
for i in {0..119}; do
    printf -v title 'ORBIT   /   %03d' "$i"
    magick -seed "$((i+1))" -size 320x180 plasma:fractal -modulate "80,135,$((i*37%200))" \
        -resize 1280x720 -attenuate 0.13 -seed "$i" +noise Gaussian \
        -font "${FONT:-$(fc-match -f '%{file}' sans)}" -fill white -gravity West -pointsize 46 \
        -annotate +80-145 "$title" -quality 86 "b$i.jpg"
    magick "b$i.jpg" -gravity center -crop 480x720+0+0 +repage -resize 240x360 \
        -fill '#101826bf' -draw 'rectangle 0,270 240,360' -gravity South \
        -font "${FONT:-$(fc-match -f '%{file}' sans)}" -fill white -pointsize 23 \
        -annotate +0+30 "$title" -quality 88 "p$i.jpg"
done
# PNG fixtures for the decode microbenchmark: posters with alpha, opaque backdrops,
# logos with flat colour and indexed images with a transparent colour.
font=${FONT:-$(fc-match -f '%{file}' sans)}
for i in {0..9}; do
    magick "p$i.jpg" \( -size 240x360 gradient:white-gray40 \( -size 240x360 xc:black -fill white \
        -draw 'roundrectangle 0,0 239,359 18,18' \) -compose Multiply -composite \) \
        -alpha off -compose CopyOpacity -composite "PNG32:a$i.png"
    magick "b$i.jpg" "PNG24:r$i.png"
    magick -size 800x310 xc:none -font "$font" -pointsize 150 -gravity center \
        -fill "hsl($((i*36)),70%,55%)" -stroke white -strokewidth 6 -annotate +0+0 "ORBIT $i" "PNG32:l$i.png"
    magick "b$i.jpg" -resize 480x270 \( -size 480x270 xc:black -fill white \
        -draw 'roundrectangle 0,0 479,269 24,24' \) -alpha off -compose CopyOpacity -composite \
        -colors 255 "PNG8:i$i.png"
done
tar -cf media.tar ./p{0..119}.jpg ./b{0..119}.jpg ./{a,r,l,i}{0..9}.png
