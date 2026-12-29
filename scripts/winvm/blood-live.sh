#!/usr/bin/env bash
# scripts/bp-lock.sh winbuild-vm -- bash scripts/winvm/blood-live.sh CUT BOARD.kicad_pcb OUTPUT_DIR [EXTRA_BOARD ...]
# For hub edits on bp-winbuild set BLOOD_BUN to a Windows bun.exe and BLOOD_SOURCE to the Blood checkout.
# BLOOD_SHEETS=1 also runs the multi-sheet regression (interactive on bp-win, headless on bp-winbuild).
# BLOOD_LETTERS_BOARD and BLOOD_K9_BOARD add headless edit-only fixtures with cached footprint text (require BLOOD_BUN).
# BLOOD_EXPORTS=1 runs the exact hub export commands with a Windows bridge recorder.
# BLOOD_DOCK_PYTHON points to a standalone Windows Python folder with numpy, pillow and pymupdf.
# BLOOD_QR_DIR points to KiCad QA data/pcbnew containing api_kitchen_sink for the Windows DRC probe.
# BLOOD_SWEEP_DIR optionally stages a tree of demo projects for the headless native-only export sweep.
# BLOOD_GLYPH_RUNTIME optionally compares four layers against a matching Linux bundle during a sweep.
# BLOOD_GLYPH_FONTS optionally stages a directory of open TTF fixtures and licenses for that comparison only.
# CUT includes hub, GPUI, Blood and SexyRendr. Only scratch copies reach Windows.
set -euo pipefail
# Use scripts/bp-lock.sh bp-win-ui for the interactive desktop VM.
case ${BP_LOCK_NAME:-} in
    bp-win-ui) export WINBUILD_VM=bp-win ;;
    winbuild-vm) export WINBUILD_VM=bp-winbuild ;;
    *) [[ ${BLOOD_STAGE_ONLY:-} == 1 ]] || { echo "Require winbuild-vm or bp-win-ui lock" >&2; exit 2; } ;;
esac
cut=$(realpath "$1")
board=$(realpath "$2")
out=$(realpath -m "$3")
cd "$(dirname "$0")/../.."
. scripts/lib-bptmp.sh
mkdir -p "$out"
stage=$(mktemp -d "$BP_TMP/blood-win.XXXXXXXX")
remote="C:/bp/$(basename "$stage")"
started=0
connected=0
cleanup() {
    rc=$?
    trap - EXIT
    if ((connected)); then
        ssh "${opts[@]}" "$host" "Remove-Item -LiteralPath '$remote' -Recurse -Force" || rc=1
    fi
    if ((started)); then scripts/winbuild-down.sh || rc=1; fi
    rm -rf "$stage"
    exit "$rc"
}
trap cleanup EXIT
mkdir -p "$stage/input"
cp scripts/winvm/blood-{render,desktop,smoke}.ps1 scripts/winvm/blood-stream.py "$stage/input/"
if [[ -n ${BLOOD_DOCK_PYTHON:-} ]]; then
    test -f "$BLOOD_DOCK_PYTHON/python.exe"
    cp -r "$BLOOD_DOCK_PYTHON" "$stage/input/python"
    cp scripts/winvm/blood-dock.py "$stage/input/"
    rsync -r --exclude=__pycache__ deploy/sexcrandr/ "$stage/input/sexcrandr-py/"
fi
if [[ -n ${BLOOD_QR_DIR:-} ]]; then
    cp "$BLOOD_QR_DIR"/api_kitchen_sink.kicad_{pcb,pro,dru} "$stage/input/"
fi
# Keep each project's settings and child sheet paths, even for repeated sheet instances.
if [[ -n ${BLOOD_SOURCE:-} ]]; then
    cp "$BLOOD_SOURCE/test/parity/cli_paths.py" "$stage/input/"
fi
# BLOOD_MODEL_DIR is a staged subset of stock models for these boards.
if [[ -n ${BLOOD_MODEL_DIR:-} ]]; then
    test -s "$cut/backplane-step2glb.exe"
    rsync -r --include='*/' --include='*.[sS][tT][eE][pP]' --include='*.[sS][tT][pP]' --include='*.wrl' --exclude='*' "$BLOOD_MODEL_DIR/" "$stage/input/models/"
fi
if [[ -n ${BLOOD_BUN:-} ]]; then
    : "${BLOOD_SOURCE:?hub edits require schematic fixtures}"
    test -s "$cut/kicad-blood/share/backplane/api.desc"
    mkdir -p "$stage/input/test/"{tools,kicad_embed}
    cp "$BLOOD_BUN" "$stage/input/test/bun.exe"
    cp test/tools/claude_standin.ts "$stage/input/test/tools/"
    cp test/kicad_embed/blood_edit_e2e.py "$stage/input/test/kicad_embed/"
fi
letter_fixtures=()
stage_letters() {
    local folder=$1 pcb=$2
    [[ -n $pcb ]] || return 0
    : "${BLOOD_BUN:?cached-letter edit test requires the stand-in agent}"
    mkdir "$stage/input/$folder"
    cp "$pcb" "${pcb%.kicad_pcb}.kicad_pro" "$stage/input/$folder/"
    letter_fixtures+=("$folder")
}
stage_letters letters "${BLOOD_LETTERS_BOARD:-}"
stage_letters k9 "${BLOOD_K9_BOARD:-}"
# Optional UI fixtures, one child|requested-pin|stored-pin line per board.
if [[ -n ${BLOOD_PROBES:-} ]]; then
    : "${BLOOD_BUN:?pin probes require Windows bun.exe}"
    mapfile -t probes < "$BLOOD_PROBES"
    mkdir -p "$stage/input/scripts/winvm"
    cp scripts/winvm/blood-probe.mjs "$stage/input/scripts/winvm/"
fi
if [[ ${BLOOD_SHEETS:-} == 1 ]]; then
    : "${BLOOD_BUN:?multi-sheet tests require Windows bun.exe}"
    mkdir -p "$stage/input/test/kicad_embed/lib"
    cp test/kicad_embed/blood_sheets_e2e.py "$stage/input/test/kicad_embed/"
    cp test/kicad_embed/lib/hub_rpc.mjs "$stage/input/test/kicad_embed/lib/"
fi
if [[ -n ${BLOOD_PROBES:-} || ${BLOOD_SHEETS:-} == 1 ]]; then
    mkdir -p "$stage/input/native/host/src"
    cp test/wire.mjs test/wire-codec.js "$stage/input/test/"
    cp native/host/src/wire_dict.rs "$stage/input/native/host/src/"
fi
if [[ ${BLOOD_EXPORTS:-} == 1 || -n ${BLOOD_SWEEP_DIR:-} ]]; then
    if [[ ${BLOOD_EXPORTS:-} == 1 ]]; then : "${BLOOD_SOURCE:?hub export commands require schematics}"; fi
    mkdir -p "$stage/input/"{test/kicad_embed,native/host/crates/bp-kicad-core/src}
    cp test/kicad_embed/blood_bridge_e2e.py "$stage/input/test/kicad_embed/"
    cp native/host/crates/bp-kicad-core/src/cad.rs "$stage/input/native/host/crates/bp-kicad-core/src/"
fi
if [[ -n ${BLOOD_SWEEP_DIR:-} ]]; then
    mkdir -p "$stage/input/test/kicad_embed/lib"
    cp test/kicad_embed/lib/interchange_diff.py "$stage/input/test/kicad_embed/lib/"
    cp test/kicad_embed/blood_sweep_e2e.py "$stage/input/test/kicad_embed/"
    rsync -r --exclude='.git' --exclude='*-backups' "$BLOOD_SWEEP_DIR/" "$stage/input/demos/"
    if [[ -n ${BLOOD_GLYPH_RUNTIME:-} ]]; then
        cmp "$cut/kicad-blood/REVISION" "$BLOOD_GLYPH_RUNTIME/REVISION"
        cp scripts/winvm/blood-glyphs.py "$stage/input/"
        if [[ -n ${BLOOD_GLYPH_FONTS:-} ]]; then
            mkdir -p "$stage/input/glyph-data/fonts"
            rsync -r --include='*.ttf' --include='*.txt' --exclude='*' "$BLOOD_GLYPH_FONTS/" "$stage/input/glyph-data/fonts/"
            compgen -G "$stage/input/glyph-data/fonts/*.ttf" >/dev/null || { echo "No glyph fixture fonts" >&2; exit 2; }
        fi
        python3 "$stage/input/blood-glyphs.py" "$BLOOD_GLYPH_RUNTIME" "$stage/input/demos" "$out/glyphs-linux.json"
    fi
    board_count=$(find "$stage/input/demos" -type f -name '*.kicad_pcb' | wc -l)
    ((board_count > 0)) || { echo "No demo boards to sweep" >&2; exit 2; }
fi
shift 3
boards=("$board" "$@")
for i in "${!boards[@]}"; do
    path=$(realpath "${boards[$i]}")
    stem=${path%.kicad_pcb}
    dest="$stage/input/project-$i"
    mkdir "$dest"
    if [[ -n ${BLOOD_PROBES:-} ]]; then
        printf '%s\n' "${probes[$i]:?missing pin fixture}" > "$dest/probe.txt"
    fi
    # The project's sheet table names the original root. Keep all stems intact.
    cp "$path" "$dest/"
    cp "$stem.kicad_pro" "$dest/"
    if [[ -f $stem.kicad_dru ]]; then cp "$stem.kicad_dru" "$dest/"; fi
    if [[ -n ${BLOOD_MODEL_DIR:-} ]]; then
        for dir in 3d easyeda2kicad.3dshapes; do
            local_models="$(dirname "$path")/$dir"
            if [[ -d $local_models && ! -L $local_models ]]; then
                rsync -r --include='*/' --include='*.[sS][tT][eE][pP]' --include='*.[sS][tT][pP]' --include='*.wrl' --exclude='*' "$local_models/" "$dest/$dir/"
            fi
        done
    fi
    # DRC and ERC also need the project's library tables and local parts.
    sheets=()
    if [[ -n ${BLOOD_SOURCE:-} ]]; then sheets=(--include='*.kicad_sch'); fi
    rsync -r --prune-empty-dirs --exclude='.*' --exclude='backup/' --exclude='*-backups/' --include='*/' \
        --include='/fp-lib-table' --include='/sym-lib-table' --include='*.kicad_sym' --include='*.kicad_mod' \
        "${sheets[@]}" --exclude='*' "$(dirname "$path")/" "$dest/"
done
for file in backplane-hub.exe backplane-gpui.exe backplane-sexcrandr.exe kicad-blood/blood-kicad-cli.exe kicad-blood/kicad_blood.dll; do
    test -s "$cut/$file" || { echo "Missing $file" >&2; exit 1; }
done
# The headless VM never launches Chromium. Leave the large CEF libraries
# out of that transfer, but exercise the full client cut on the UI VM.
exclude=()
if [[ ${WINBUILD_VM:-} == bp-winbuild ]]; then
    exclude=(--exclude=./libcef.dll --exclude=./locales --exclude=./resources.pak)
fi
tar -cf - "${exclude[@]}" -C "$cut" . -C "$PWD" assets -C "$stage/input" . | gzip -6 > "$stage/package.tar.gz"
du -h "$stage/package.tar.gz"
if [[ ${BLOOD_STAGE_ONLY:-} == 1 ]]; then
    tar -tzf "$stage/package.tar.gz" > "$out/package.list"
    exit 0
fi
if [[ $WINBUILD_VM == bp-win ]]; then : "${BLOOD_SOURCE:?desktop schematic tests require BLOOD_SOURCE}"; fi
started=1
if [[ $WINBUILD_VM == bp-win ]]; then
    # Session 0 has no DirectX compositor. Use the UI VM's existing
    # test/windows/rig/sessagent.ps1 and verify the package before unpacking.
    . "$(cd "$(dirname "$0")/.." && pwd)/lib-fleet.sh"
    rg=$(bp_winvm_rg)
    az vm start -g "$rg" -n bp-win -o none
    job=$(basename "$stage")
    digest=$(sha256sum "$stage/package.tar.gz" | cut -d' ' -f1)
    for _ in {1..30}; do
        if tailscale ping --c 1 --until-direct=false bp-win >/dev/null 2>&1; then break; fi
        sleep 2
    done
    printf '%s  %s.tar.gz\n' "$digest" "$job" > "$out/package.sha256"
    # Relay throughput can be below 100 KiB/s. Keep the transfer bounded
    # and report failures even when the outer work watcher loses its exit status.
    timeout 5400 tailscale file cp --update-interval=30s --name "$job.tar.gz" "$stage/package.tar.gz" bp-win: >"$out/transfer.log" 2>&1 || {
        code=$?
        echo "Taildrop failed (exit $code)" | tee -a "$out/transfer.log" >&2
        exit "$code"
    }
    # The idle watchdog can hold the VM's one Run Command slot. Only retry
    # a rejected submission, never an ambiguous in-flight test.
    run_desktop_job() {
        local attempt
        for attempt in {1..8}; do
            if az vm run-command invoke -g "$rg" -n bp-win --command-id RunPowerShellScript \
                --scripts "$1" --query 'value[0].message' -o tsv 2>"$stage/azure.err"; then
                return 0
            fi
            cat "$stage/azure.err" >&2
            grep -Fq '(Conflict) Run command extension execution is in progress' "$stage/azure.err" || return 1
            if ((attempt < 8)); then sleep 15; fi
        done
        return 1
    }
    dock_count=0
    if [[ -n ${BLOOD_DOCK_PYTHON:-} ]]; then dock_count=${#boards[@]}; fi
    run_desktop_job "
        \$ErrorActionPreference='Stop'
        cd C:/bp/sess
        Get-Content agent.log -Tail 1
        try {
            Set-Content -Encoding Ascii '$job.ps1' -Value @'
\$ErrorActionPreference='Stop'
\$pkg=Join-Path \$env:USERPROFILE 'Downloads/$job.tar.gz'
for (\$n=0; \$n -lt 30 -and !(Test-Path \$pkg); \$n++) { Start-Sleep -Seconds 1 }
if (!(Test-Path \$pkg)) { throw 'No Taildrop package in Downloads' }
if ((Get-FileHash \$pkg -Algorithm SHA256).Hash -ne '$digest') { throw 'Package digest mismatch' }
try {
    New-Item -ItemType Directory '$remote' | Out-Null
    cd '$remote'
    tar -xzf \$pkg
    if (\$LASTEXITCODE) { throw 'Extraction failed' }
    \$failed=0
    foreach (\$i in 0..$((${#boards[@]} - 1))) {
        \$pcb=(Get-ChildItem ./project-\$i -Filter *.kicad_pcb).FullName
        \$views = @('pcb','sch')
        if (Test-Path ./blood-dock.py) { \$views += 'studio' }
        foreach (\$doc in \$views) {
            Write-Output \"Starting project-\$i \$doc\"
            \$ErrorActionPreference='Continue'
            powershell.exe -NoProfile -ExecutionPolicy Bypass -File ./blood-desktop.ps1 -Board \$pcb -Document \$doc 2>&1 | ForEach-Object { \"\$_\" }
            \$ErrorActionPreference='Stop'
            if (\$LASTEXITCODE) { Write-Output \"Failure project-\$i \$doc (\$LASTEXITCODE)\"; \$failed++ }
        }
        if (Test-Path ./test/kicad_embed/blood_sheets_e2e.py) {
            \$env:PATH='$remote/test;' + \$env:PATH
            \$env:BP_TMP=(Get-Location).Path
            \$env:HUB_BIN=(Resolve-Path ./backplane-hub.exe).Path
            \$env:CLIENT_BIN=(Resolve-Path ./backplane-gpui.exe).Path
            \$env:BACKPLANE_KICAD_BLOOD=(Resolve-Path ./kicad-blood).Path
            \$ErrorActionPreference='Continue'
            \$sheetLog = python -X utf8 ./test/kicad_embed/blood_sheets_e2e.py --desktop ([IO.Path]::ChangeExtension(\$pcb, 'kicad_sch')) 2>&1 | ForEach-Object { \"\$_\" }
            \$sheetExit = \$LASTEXITCODE
            \$sheetLog
            \$count = @(\$sheetLog | Where-Object { \$_ -match '\[PASS\]' }).Count
            Write-Output \"Sheet assertions project-\$i passed=\$count exit=\$sheetExit\"
            if (\$sheetExit -or !(\$sheetLog -contains 'all passed')) { Write-Output \"Failure project-\$i sheets\"; \$failed++ }
            else { Write-Output \"Sheets verified project-\$i\" }
            \$ErrorActionPreference='Stop'
        }
    }
    exit \$failed
} finally {
    cd C:/bp/sess
    Remove-Item -LiteralPath \$pkg -Force
    Remove-Item -LiteralPath '$remote' -Recurse -Force
}
'@
            Move-Item '$job.ps1' 'in/$job.ps1'
            for (\$n=0; \$n -lt 2000 -and !(Test-Path 'out/$job.done'); \$n++) { Start-Sleep -Seconds 1 }
            Get-Content 'out/$job.log' -Tail 12
            # Azure only returns the last 4096 bytes. Keep diagnostics before the compact totals.
            Select-String -Path 'out/$job.log' -Pattern '\[FAIL\]|^Desktop failure' | Select-Object -First 3 | ForEach-Object { \$_.Line }
            Select-String -Path 'out/$job.log' -Pattern '^Desktop verified|^Dock verified|^Studio scene verified|^Pin verified|^Sheets verified|^Sheet assertions|^Failure project|^Cleanup failure' | ForEach-Object { \$_.Line }
            if (!(Test-Path 'out/$job.done')) { throw 'Desktop session timeout' }
            if ([int](Get-Content 'out/$job.done') -ne 0) { throw 'Desktop job failed' }
            \$passed = @(Select-String -Pattern '^Desktop verified ' -Path 'out/$job.log')
            \$docks = @(Select-String -Pattern '^Dock verified ' -Path 'out/$job.log')
            if (\$docks.Count -ne $dock_count) { throw 'Unexpected number of docked frames' }
            if (\$passed.Count -eq $((2 * ${#boards[@]}))) { 'Desktop session verified' }
        } finally {
            Remove-Item '$job.ps1','in/$job.ps1','out/$job.ps1','out/$job.log','out/$job.done' -EA SilentlyContinue
        }" | tee "$out/desktop.log"
    grep -Fq 'Desktop session verified' "$out/desktop.log"
    exit 0
fi
host=$(scripts/winbuild-up.sh)
opts=(-o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=30)
case "$host" in *@*) opts+=(-i "${WINBUILD_KEY:-$HOME/.ssh/bp-win}" -o IdentitiesOnly=yes -o PubkeyAcceptedAlgorithms=+ssh-ed25519 -o StrictHostKeyChecking=yes -o HostKeyAlias="$WINBUILD_VM");; esac
ssh "${opts[@]}" "$host" "New-Item -ItemType Directory '$remote' -ErrorAction Stop | Out-Null"
connected=1
timeout 5400 scp "${opts[@]}" "$stage/package.tar.gz" "$host:$remote/"
ssh "${opts[@]}" "$host" "cd '$remote'; tar -xzf package.tar.gz; exit \$LASTEXITCODE"
rc=0
if [[ -n ${BLOOD_QR_DIR:-} ]]; then
    ssh "${opts[@]}" "$host" "cd '$remote'
        ./kicad-blood/blood-kicad-cli.exe pcb drc --format json -o qr.json api_kitchen_sink.kicad_pcb
        if (\$LASTEXITCODE) { throw 'QR DRC failed' }
        \$report = Get-Content -Raw qr.json | ConvertFrom-Json
        \$hit = \$report.violations | Where-Object {
            \$_.type -eq 'clearance' -and \$_.layer -eq 'F.Cu' -and
            \$_.items.uuid -contains '705675f1-5a54-4ef0-bc6c-93b7d057008e' -and
            \$_.items.uuid -contains '98ab137c-f925-4075-af50-4ac8fe13c14d'
        }
        if (!\$hit) { throw 'Missing QR copper clearance' }
        'QR copper clearance verified: ' + \$hit.description" 2>&1 | tee "$out/qr.log" || rc=1
    grep -Fq 'QR copper clearance verified' "$out/qr.log" || rc=1
fi
if [[ ${BLOOD_EXPORTS:-} == 1 ]]; then
    ssh "${opts[@]}" "$host" "
        \$ErrorActionPreference='Stop'
        \$env:BP_TMP='$remote'
        Remove-Item Env:BACKPLANE_STEP2GLB -ErrorAction SilentlyContinue
        Set-Location -LiteralPath (New-Item -ItemType Directory -Path '$remote/empty-bridge').FullName
        if (Test-Path '$remote/models') { \$env:KICAD10_3DMODEL_DIR='$remote/models' }
        \$boards=@(Get-ChildItem '$remote/project-*/*.kicad_pcb' | ForEach-Object { \$_.FullName })
        python -X utf8 '$remote/test/kicad_embed/blood_bridge_e2e.py' '$remote/kicad-blood' @boards
        exit \$LASTEXITCODE" 2>&1 | tee "$out/exports.log" || rc=1
    grep -Fq 'commands:' "$out/exports.log" || rc=1
fi
if [[ -n ${BLOOD_BUN:-} ]]; then
    ssh "${opts[@]}" "$host" "cd '$remote'; ./kicad-blood/kicad-blood-ipc.exe --api-descriptor native.desc; if (\$LASTEXITCODE -or !(Test-Path native.desc) -or (Get-FileHash native.desc).Hash -ne (Get-FileHash ./kicad-blood/share/backplane/api.desc).Hash) { throw 'Windows descriptor mismatch' }; 'Windows descriptor matches bundle'" 2>&1 | tee "$out/descriptor.log" || rc=1
    grep -Fq 'Windows descriptor matches bundle' "$out/descriptor.log" || rc=1
fi
# Optional cargo xwin test --no-run -p bp-plat --lib executable, staged only for tests.
if [[ -f "$cut/bp-plat-tests.exe" ]]; then
    ssh "${opts[@]}" "$host" "cd '$remote'; ./bp-plat-tests.exe pipe_owner_tests; exit \$LASTEXITCODE" 2>&1 | tee "$out/pipe-owner.log" || rc=1
    grep -Eq 'test result: ok\. [1-9][0-9]* passed' "$out/pipe-owner.log" || rc=1
fi
run_edits() {
    local folder=$1 log=$2
    ssh "${opts[@]}" "$host" "cd '$remote'; \$env:PATH='$remote/test;' + \$env:PATH; \$env:BP_TMP=(Get-Location).Path; \$env:HUB_BIN=(Resolve-Path ./backplane-hub.exe).Path; \$env:BACKPLANE_KICAD_BLOOD=(Resolve-Path ./kicad-blood).Path; python -X utf8 ./test/kicad_embed/blood_edit_e2e.py (Get-ChildItem ./$folder -Filter *.kicad_pcb).FullName; exit \$LASTEXITCODE" 2>&1 | tee "$log" || return 1
    grep -Fq 'all passed' "$log" || return 1
}
for folder in "${letter_fixtures[@]}"; do
    run_edits "$folder" "$out/$folder.log" || rc=1
    # A skipped fixture must never count as evidence for a transformation.
    for action in moved turned flipped; do
        grep -F '[PASS]' "$out/$folder.log" | grep -F "a $action footprint's saved letters" >/dev/null || rc=1
    done
done
run() {
    local test=$1 marker=$2
    shift 2
    ssh "${opts[@]}" "$host" "cd '$remote'; if (Test-Path ./vk_swiftshader_icd.json) { \$env:VK_DRIVER_FILES=(Resolve-Path ./vk_swiftshader_icd.json).Path; \$env:VK_ICD_FILENAMES=\$env:VK_DRIVER_FILES }; powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File ./blood-$test.ps1 -Board (Get-ChildItem ./project-$i -Filter *.kicad_pcb).FullName $*; exit \$LASTEXITCODE" 2>&1 | tee "$out/$test$suffix.log" || return 1
    grep -Fq "$marker" "$out/$test$suffix.log"
}
for i in "${!boards[@]}"; do
    suffix=
    if ((i)); then suffix="-$i"; fi
    echo "Board $i: $(basename "${boards[$i]}")"
    if run render 'changed samples' -Bin "$remote" -Output "$remote/render$suffix.png" -AssemblyOutput "$remote/assembly$suffix.png"; then
        scp "${opts[@]}" "$host:$remote/render$suffix.png" "$host:$remote/assembly$suffix.png" "$out/"
    else
        rc=1
    fi
    if [[ -n ${BLOOD_SOURCE:-} ]]; then
        ssh "${opts[@]}" "$host" "cd '$remote'; python ./cli_paths.py ./kicad-blood/blood-kicad-cli.exe (Get-ChildItem ./project-$i -Filter *.kicad_pcb).FullName ([IO.Path]::ChangeExtension((Get-ChildItem ./project-$i -Filter *.kicad_pcb).FullName, 'kicad_sch')); exit \$LASTEXITCODE" 2>&1 | tee "$out/cli$suffix.log" || rc=1
        grep -Fq 'path checks passed' "$out/cli$suffix.log" || rc=1
    fi
    if [[ -n ${BLOOD_BUN:-} ]]; then
        run_edits "project-$i" "$out/edit$suffix.log" || rc=1
        if [[ ${BLOOD_SHEETS:-} == 1 ]]; then
            ssh "${opts[@]}" "$host" "cd '$remote'; \$env:PATH='$remote/test;' + \$env:PATH; \$env:BP_TMP=(Get-Location).Path; \$env:HUB_BIN=(Resolve-Path ./backplane-hub.exe).Path; \$env:BACKPLANE_KICAD_BLOOD=(Resolve-Path ./kicad-blood).Path; python -X utf8 ./test/kicad_embed/blood_sheets_e2e.py ([IO.Path]::ChangeExtension((Get-ChildItem ./project-$i -Filter *.kicad_pcb).FullName, 'kicad_sch')); exit \$LASTEXITCODE" 2>&1 | tee "$out/sheets$suffix.log" || rc=1
            grep -Fq 'all passed' "$out/sheets$suffix.log" || rc=1
        fi
    fi
done
if [[ -n ${BLOOD_SWEEP_DIR:-} ]]; then
    if [[ -n ${BLOOD_GLYPH_RUNTIME:-} ]]; then
        ssh "${opts[@]}" "$host" "cd '$remote'; python -X utf8 ./blood-glyphs.py ./kicad-blood ./demos glyphs-win.json; exit \$LASTEXITCODE" &&
            scp "${opts[@]}" "$host:$remote/glyphs-win.json" "$out/" &&
            diff -u "$out/glyphs-linux.json" "$out/glyphs-win.json" || rc=1
    fi
    # Retrieve the detailed rows even on export failures. No stock CLI on the VM.
    ssh "${opts[@]}" "$host" "
        \$ErrorActionPreference='Stop'
        \$env:BP_TMP='$remote'
        Remove-Item Env:BACKPLANE_STEP2GLB -ErrorAction SilentlyContinue
        Set-Location -LiteralPath (New-Item -ItemType Directory -Path '$remote/empty-sweep').FullName
        python -X utf8 '$remote/test/kicad_embed/blood_sweep_e2e.py' '$remote/kicad-blood' --json '$remote/sweep.json' '$remote/demos'
        exit \$LASTEXITCODE" 2>&1 | tee "$out/sweep.log" || rc=1
    scp "${opts[@]}" "$host:$remote/sweep.json" "$out/sweep.json" || rc=1
    grep -Eq "^$board_count boards, .*: [1-9][0-9]* made" "$out/sweep.log" || rc=1
fi
i=0
suffix=
run smoke 'Blood named pipe completed the NNG handshake' -Bin "$remote" || rc=1
exit "$rc"
