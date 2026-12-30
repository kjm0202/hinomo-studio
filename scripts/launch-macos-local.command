#!/bin/zsh
# Use the verified test models without changing the user's default app library.
# --check requires the nine original model directories and reports missing
# optional Kiyo LTX, SeedVR2 7B and DiffuEraser directories without opening the app.
emulate -LR zsh
set -eu

root=${0:A:h:h}
app="$root/target/release/bundle/macos/Hinomo Studio.app"
models=${HINOMO_TEST_MODELS_DIR:-"$root/tmp/mac-port/engines-arm64/data/models"}

if (( $# > 1 )) || [[ ${1:-} != "" && ${1:-} != "--check" ]]; then
    print -u2 "Usage: ${0:t} [--check]"
    exit 2
fi
if [[ ! -d "$app" || ! -d "$models" || "${models:t}" != models || -L "$models" ]]; then
    print -u2 "The local app or its model store is missing. See docs/MACOS.md."
    exit 1
fi
data=${models:A:h}
resources="$app/Contents/Resources/engines"
/usr/bin/codesign --verify --deep --strict "$app"
for manifest in "$resources"/*/macos-arm64/pyproject.toml; do
    engine=${manifest:h:h:t}
    if [[ -L "$data/models/$engine" ]]; then
        print -u2 "Linked model directory is unsupported for $engine."
        exit 1
    fi
    if [[ ${1:-} == "--check" && ! -d "$data/models/$engine" ]]; then
        if [[ ! -e "$data/models/$engine" &&
              ( "$engine" == mosaic-kukkiri-kiyo-ltx-v12 || "$engine" == watermark-diffueraser ||
                "$engine" == upscale-seedvr2-7b ) ]]; then
            print "Optional model directory not installed: $engine"
            continue
        fi
        print -u2 "Missing local model directory for $engine."
        exit 1
    fi
done
print "Local Hinomo data folder: $data"
if [[ ${1:-} == "--check" ]]; then
    print "Signature and model directories checked. No app window opened."
    exit 0
fi
exec /usr/bin/open -n --env "HINOMO_DATA_DIR=$data" --env "HINOMO_ENGINES_DIR=$resources" "$app"
