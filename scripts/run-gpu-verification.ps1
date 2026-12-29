[CmdletBinding()]
param(
    [string]$OutputDir = 'dist/verification',
    [switch]$DryRun,
    [switch]$RunRealLama,
    [switch]$RunRealLamaRocm,
    [switch]$RunNvencSuite,
    [switch]$RunAmfSuite,
    [switch]$ListNvencTests,
    [switch]$ListAmfTests,
    [switch]$KeepRawLog
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (@($DryRun, $RunRealLama, $RunRealLamaRocm, $RunNvencSuite, $RunAmfSuite, $ListNvencTests, $ListAmfTests | Where-Object { $_ }).Count -gt 1) {
    throw 'Choose only one verification mode.'
}

$nvencTests = @(
    'runtime::tests::m3b_submit_job_video_stt_dual_translation_soft_mux_and_untranslated_warning'
    'runtime::tests::m4_submit_job_dry_run_e2e_diffueraser_ltx_seedvr2'
    'runtime::tests::major_3_progress_events_drain_before_terminal_state_and_never_revert'
    'runtime::tests::minor_1_hardware_tier_presets_apply_when_stage_params_omitted'
    'runtime::tests::minor_2_restart_resume_preserves_original_nvenc_codec'
    'runtime::tests::minor_4_list_jobs_preserves_deterministic_newest_first_order'
    'runtime::tests::multistage_submit_job_runs_default_and_custom_stage_orders'
    'runtime::tests::resume_job_skips_completed_stage_one_and_drains_progress'
    'runtime::tests::resume_reuses_nvenc_checkpoint'
    'tests::m1_submit_job_runs_cancels_and_completes_from_non_tokio_thread'
    'private_completion_and_cancellation_keep_summary_events_and_storage_anonymous'
    'ffv1_checkpoint_and_nvenc_output_preserve_the_audio_packets'
    'probe_frame_extraction_and_clip_range_audio_mux_work_end_to_end'
    'soft_mux_srt_into_mp4_and_mkv_preserves_audio_and_subtitle_streams'
    'lama_ffv1_to_nvenc_with_clip_range_audio_and_private_mode'
    'custom_stage_order_executes_in_specified_order'
    'default_three_stage_pipeline_with_clip_range_audio_and_cleanup'
    'hardware_tier_detection_presets_and_tspan_oom_tile_backoff'
    'interrupted_stage_two_resumes_without_reexecuting_stage_one'
    'major_1_scheduler_concurrent_double_resume_allows_only_one_and_preserves_completion'
    'm3b_parallel_remote_local_fallback_dual_srt_and_soft_mux'
    'diffusion_three_stage_chaining_checkpoint_resume_and_queue_stability'
)
$amfTests = $nvencTests + 'h264_amf_and_hevc_amf_hardware_encode_roundtrip'
if ($ListNvencTests) { return $nvencTests }
if ($ListAmfTests) { return $amfTests }

$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$redactions = [ordered]@{
    '<REPO>' = $repo
    '<HOME>' = $env:USERPROFILE
    '<USER>' = $env:USERNAME
    '<HOST>' = $env:COMPUTERNAME
}
$patterns = [ordered]@{}
foreach ($label in $redactions.Keys) {
    $value = $redactions[$label]
    if ([string]::IsNullOrWhiteSpace($value)) { continue }
    $pattern = [regex]::Escape($value) -replace '\\\\', '[\\/]+'
    if ($label -in '<USER>', '<HOST>') {
        $pattern = '(?<![\p{L}\p{N}_])' + $pattern + '(?![\p{L}\p{N}_])'
    }
    $patterns[$label] = $pattern
}

function Sanitize-Text([string]$Text) {
    foreach ($label in $patterns.Keys) {
        $Text = $Text -replace $patterns[$label], $label
    }
    return $Text
}

function Assert-NoSensitivePaths([string]$Text) {
    foreach ($pattern in $patterns.Values) {
        if ($Text -match $pattern) { throw 'Sensitive value detected. Report withheld.' }
    }
    foreach ($value in $env:USERNAME, $env:COMPUTERNAME) {
        if ($value -and $Text.IndexOf($value, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw 'Sensitive value detected. Report withheld.'
        }
    }
}

function Invoke-Native([string]$Name, [string]$Arguments, [hashtable]$Overrides = @{}) {
    $command = Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($null -eq $command) { return $null }
    $process = [Diagnostics.Process]::new()
    try {
        $process.StartInfo.FileName = $command.Source
        $process.StartInfo.Arguments = $Arguments
        $process.StartInfo.WorkingDirectory = $repo
        $process.StartInfo.UseShellExecute = $false
        $process.StartInfo.RedirectStandardOutput = $true
        $process.StartInfo.RedirectStandardError = $true
        $process.StartInfo.CreateNoWindow = $true
        $process.StartInfo.StandardOutputEncoding = [Text.Encoding]::UTF8
        $process.StartInfo.StandardErrorEncoding = [Text.Encoding]::UTF8
        foreach ($key in $Overrides.Keys) {
            $process.StartInfo.EnvironmentVariables[$key] = $Overrides[$key]
        }
        [void]$process.Start()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if ($Name -in 'nvidia-smi', 'hipInfo' -and !$process.WaitForExit(5000)) {
            $process.Kill()
            return $null
        }
        $process.WaitForExit()
        return @{
            exit_code = $process.ExitCode
            text = $stdout.GetAwaiter().GetResult() + [Environment]::NewLine + $stderr.GetAwaiter().GetResult()
        }
    } catch {
        return $null
    } finally {
        $process.Dispose()
    }
}

function Get-Version([string]$Name, [string]$Arguments, [string]$Pattern) {
    $result = Invoke-Native $Name $Arguments
    if ($null -ne $result -and $result.exit_code -eq 0 -and $result.text -match $Pattern) {
        return Sanitize-Text $Matches[1]
    }
    return $null
}

function Read-Roi([string]$Json) {
    $roi = ConvertFrom-Json -InputObject $Json
    return [ordered]@{
        roi_before_mean_rgb = [double]$roi.roi_before_mean_rgb
        roi_after_mean_rgb = [double]$roi.roi_after_mean_rgb
        roi_mean_abs_diff = [double]$roi.roi_mean_abs_diff
        outside_mean_abs_diff = [double]$roi.outside_mean_abs_diff
    }
}

function Read-Encoders([string]$Log) {
    [regex]::Matches($Log, '(?m)^\[GPU\] Verified encoder: ((?:hevc|h264|av1)_(?:nvenc|amf))\r?$') |
        ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
}

function Read-LamaLog([string]$Log, $Scenario) {
    $evidence = $Scenario.evidence
    $metrics = $Scenario.metrics
    $isRocm = $Scenario.id -ceq 'm2_wave3_real_lama_rocm_vertical_e2e'
    $backend = if ($isRocm) { 'rocm' } else { 'cuda' }
    $versionKey = if ($isRocm) { 'hip_version' } else { 'cuda_version' }
    $encoder = if ($isRocm) { 'hevc_amf' } else { 'hevc_nvenc' }
    $evidence.encoders = @(Read-Encoders $Log)
    foreach ($line in $Log -split '\r?\n') {
        if ($line -notmatch '\[E2E\] (.+)$') { continue }
        $event = $Matches[1]
        if ($event -match '^(CUDA|ROCm) check: (\{.*\})$') {
            if ($Matches[1] -ine $backend) { throw 'Unexpected compute backend.' }
            $check = ConvertFrom-Json -InputObject $Matches[2]
            if (!$check.PSObject.Properties['device'] -or !$check.PSObject.Properties['matmul_finite'] -or
                !$check.PSObject.Properties[$versionKey] -or [string]::IsNullOrWhiteSpace($check.$versionKey) -or
                $check.device -isnot [string] -or [string]::IsNullOrWhiteSpace($check.device) -or
                $check.matmul_finite -isnot [bool]) { continue }
            $Scenario["$($backend)_used"] = $check.matmul_finite
            $evidence[$backend] = [ordered]@{
                device = Sanitize-Text $check.device
                matmul_finite = $check.matmul_finite
            }
            foreach ($key in 'torch', $versionKey) {
                if ($check.PSObject.Properties[$key]) {
                    $evidence[$backend][$key] = Sanitize-Text $check.$key
                }
            }
            if (!$isRocm -and $check.PSObject.Properties['capability']) {
                $evidence.cuda.capability = @($check.capability)
            }
        } elseif ($event -match '^Install OK in ([\d.]+)s, disk_bytes=(\d+)') {
            $evidence.install = [ordered]@{
                duration_sec = [double]$Matches[1]
                disk_bytes = [long]$Matches[2]
            }
        } elseif ($event -match '^PreviewSample OK in ([\d.]+)s \((\d+) frames, private_subdirs=(\d+)\): (\{.*\})$') {
            $evidence.preview = [ordered]@{
                duration_sec = [double]$Matches[1]
                frames = [int]$Matches[2]
                private_subdirs = [int]$Matches[3]
                roi = Read-Roi $Matches[4]
            }
        } elseif ($event -match '^Full Job .+ completed in ([\d.]+)s \(([\d.]+) fps for (\d+) frames\); VRAM used before/peak/after = (\d+)/(\d+)/(\d+) MiB \(free before/min/after = (\d+)/(\d+)/(\d+) MiB\)$') {
            $evidence.full_job = [ordered]@{
                duration_sec = [double]$Matches[1]
                frames = [int]$Matches[3]
                free_before_mb = [int]$Matches[7]
                free_after_mb = [int]$Matches[9]
            }
            $metrics.fps = [double]$Matches[2]
            $metrics.vram_before_mb = [int]$Matches[4]
            $metrics.peak_vram_mb = [int]$Matches[5]
            $metrics.vram_after_mb = [int]$Matches[6]
            $metrics.min_free_vram_mb = [int]$Matches[8]
        } elseif ($event -match '^Final MP4 ffprobe: (\d+)x(\d+), (\d+)/(\d+) fps, ([\d.]+)s, video=([\w-]+), audio=(\[.*\]), bytes=(\d+)$') {
            $evidence.ffprobe = [ordered]@{
                width = [int]$Matches[1]
                height = [int]$Matches[2]
                fps_numerator = [int]$Matches[3]
                fps_denominator = [int]$Matches[4]
                duration_sec = [double]$Matches[5]
                video = $Matches[6]
                audio = [string[]](ConvertFrom-Json -InputObject $Matches[7])
            }
            $metrics.output_bytes = [long]$Matches[8]
        } elseif ($event -match '^Final MP4 ROI metrics: (\{.*\})$') {
            $evidence.final_roi = Read-Roi $Matches[1]
        } elseif ($event -match '^Uninstall OK: installed=(true|false), disk_bytes=(\d+)$') {
            $evidence.uninstall = [ordered]@{
                installed = [bool]::Parse($Matches[1])
                disk_bytes = [long]$Matches[2]
            }
        }
    }

    $checks = @(
        foreach ($key in 'ffprobe', 'final_roi') {
            if ($evidence.Contains($key)) {
                @{ name = $key; status = 'pass'; message = 'E2E check completed.'; metrics = $evidence[$key] }
            }
        }
    )
    $overall = 'inconclusive'
    if ($checks.Count -eq 2) { $overall = 'pass' }
    $Scenario.artifact_verification = @{ overall = $overall; checks = $checks }
    if ($evidence.exit_code -ne 0 -or $Log -match 'test result: FAILED') {
        $Scenario.status = 'failed'
        $Scenario.notes = 'Cargo test failed.'
    } elseif ($Log -match 'SKIP:|Skipping fixture tests:' -or
        $Log -cnotmatch ('(?m)^test ' + [regex]::Escape($Scenario.id) + ' \.\.\. ok\r?$') -or
        $Log -notmatch '(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured;') {
        $Scenario.notes = 'Expected one executed test.'
    } elseif (!$Scenario["$($backend)_used"] -or $evidence.encoders.Count -ne 1 -or
        $evidence.encoders[0] -cne $encoder -or !$evidence.Contains('install') -or
        !$evidence.Contains('preview') -or !$evidence.Contains('full_job') -or
        $overall -ne 'pass' -or !$evidence.Contains('uninstall') -or
        $evidence.uninstall.installed -or $evidence.uninstall.disk_bytes -ne 0) {
        $Scenario.notes = 'Incomplete or inconsistent E2E evidence.'
    } else {
        $Scenario.status = 'passed'
        $Scenario.notes = 'LaMa GPU E2E completed.'
    }
}

$sha = Get-Version 'git' 'rev-parse HEAD' '(?m)^([0-9a-f]{40}|[0-9a-f]{64})\s*$'
if (!$sha) { throw 'Cannot determine git HEAD.' }

$os = [Environment]::OSVersion
$python = if (Test-Path Env:HINOMO_PYTHON) { $env:HINOMO_PYTHON } else { 'python' }
$environment = [ordered]@{
    os = "$($os.Platform) $($os.Version)"
    gpu_name = $null
    gpu_vram_total_mb = $null
    gpu_driver = $null
    gpu_arch = $null
    ffmpeg_version = Get-Version 'ffmpeg' '-version' 'ffmpeg version ([^\s]+)'
    rustc_version = Get-Version 'rustc' '--version' 'rustc ([^\s]+)'
    python_version = Get-Version $python '--version' 'Python ([^\s]+)'
}
$gpu = $null
if (!$RunAmfSuite -and !$RunRealLamaRocm) {
    $gpu = Invoke-Native 'nvidia-smi' '--query-gpu=name,memory.total,driver_version --format=csv,noheader,nounits'
}
if ($null -ne $gpu -and $gpu.exit_code -eq 0 -and
    $gpu.text -match '(?m)^([^,\r\n]+),\s*(\d+),\s*([\d.]+)\s*$') {
    $environment.gpu_name = Sanitize-Text $Matches[1].Trim()
    $environment.gpu_vram_total_mb = [int]$Matches[2]
    $environment.gpu_driver = $Matches[3]
} elseif (!$RunNvencSuite -and !$RunRealLama) {
    $hipInfo = Invoke-Native 'hipInfo' ''
    if ($null -ne $hipInfo -and $hipInfo.exit_code -eq 0) {
        $blocks = $hipInfo.text -split '(?m)^-{10,}\s*$'
        foreach ($block in $blocks) {
            if ($block -match 'isIntegrated:\s*0' -and $block -match 'Name:\s*(.+)') {
                $environment.gpu_name = Sanitize-Text $Matches[1].Trim()
                if ($block -match 'gcnArchName:\s*([^\s:]+)') { $environment.gpu_arch = $Matches[1].Trim() }
                if ($block -match 'totalGlobalMem:\s*([\d.]+)\s*GB') {
                    $environment.gpu_vram_total_mb = [int][math]::Round([double]$Matches[1] * 1024)
                }
                break
            }
        }
    }
}
$tools = [ordered]@{
    cargo = Get-Version 'cargo' '--version' 'cargo ([^\s]+)'
    ffprobe = Get-Version 'ffprobe' '-version' 'ffprobe version ([^\s]+)'
}

$now = [DateTime]::UtcNow
$scenario = [ordered]@{
    id = 'm2_wave3_real_lama_cuda_vertical_e2e'
    category = 'real_gpu_e2e'
    status = 'skipped'
    engine_id = 'watermark-lama'
    model_version = 'big-lama.pt'
    cuda_used = $false
    rocm_used = $false
    duration_sec = 0
    metrics = [ordered]@{}
    artifact_verification = $null
    skip_reason = 'real LaMa not requested'
    notes = 'Environment checks only.'
    evidence = [ordered]@{}
}
$rawLog = $null
if ($DryRun) {
    $scenario.skip_reason = 'dry-run requested'
} elseif ($RunNvencSuite -or $RunAmfSuite) {
    $encoder = if ($RunAmfSuite) { 'amf' } else { 'nvenc' }
    $tests = if ($RunAmfSuite) { $amfTests } else { $nvencTests }
    $requiredEncoders = @("hevc_$encoder")
    $childEnv = @{ HINOMO_ENCODER_BACKEND = $encoder; HINOMO_STRICT_TESTS = '1' }
    if ($RunAmfSuite) {
        $childEnv.HINOMO_STRICT_AMF = '1'
        $requiredEncoders += 'h264_amf'
    }
    $scenario.id = "$($encoder)_hardware"
    $scenario.category = $scenario.id
    $scenario.engine_id = $null
    $scenario.model_version = $null
    $scenario.skip_reason = $null
    $scenario.status = 'failed'
    $scenario.notes = 'Cargo could not be started or captured.'
    $scenario.evidence.expected_tests = $tests
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $listing = Invoke-Native 'cargo' 'test --workspace --locked -- --list'
    $test = $null
    if ($null -ne $listing -and $listing.exit_code -eq 0) {
        $names = @([regex]::Matches($listing.text, '(?m)^(.+): test\r?$') |
            ForEach-Object { $_.Groups[1].Value })
        $expected = @($names | Where-Object { $_ -cin $tests })
        if (Compare-Object $tests $expected -CaseSensitive) {
            $scenario.notes = "$encoder test list does not match the workspace."
        } else {
            $test = Invoke-Native 'cargo' "test --workspace --locked --no-fail-fast -- --exact --show-output --test-threads=2 $($tests -join ' ')" $childEnv
        }
    } else {
        $scenario.notes = 'Cannot enumerate Rust tests.'
    }
    $scenario.duration_sec = [math]::Round($timer.Elapsed.TotalSeconds, 3)
    if ($null -ne $test) {
        $rawLog = $test.text
        $scenario.evidence.exit_code = $test.exit_code
        $passed = @([regex]::Matches($rawLog, '(?m)^test ([\w:]+) \.\.\. ok\r?$') |
            ForEach-Object { $_.Groups[1].Value })
        $scenario.evidence.passed_tests = $passed
        $scenario.evidence.encoders = @(Read-Encoders $rawLog)
        $reported = $filtered = 0
        foreach ($result in [regex]::Matches($rawLog, '(?m)^test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; (\d+) filtered out;')) {
            $reported += [int]$result.Groups[1].Value
            $filtered += [int]$result.Groups[2].Value
        }
        $scenario.notes = "$($passed.Count)/$($expected.Count) $encoder tests passed. Listed $($names.Count), reported $reported, filtered $filtered."
        if ($test.exit_code -eq 0 -and $rawLog -notmatch 'SKIP:|Skipping fixture tests:' -and
            !(Compare-Object $requiredEncoders $scenario.evidence.encoders -CaseSensitive) -and
            $reported -eq $expected.Count -and $passed.Count -eq $reported -and
            $reported + $filtered -eq $names.Count -and !(Compare-Object $expected $passed -CaseSensitive)) {
            $scenario.status = 'passed'
        }
    }
} elseif ($RunRealLama -or $RunRealLamaRocm) {
    if ($RunRealLamaRocm) {
        $scenario.id = 'm2_wave3_real_lama_rocm_vertical_e2e'
        $childEnv = @{ HINOMO_GPU_VENDOR = 'amd'; HINOMO_COMPUTE_BACKEND = 'rocm'; HINOMO_ENCODER_BACKEND = 'amf' }
    } else {
        $childEnv = @{ HINOMO_GPU_VENDOR = 'nvidia'; HINOMO_COMPUTE_BACKEND = 'cuda'; HINOMO_ENCODER_BACKEND = 'nvenc' }
    }
    $scenario.skip_reason = $null
    $scenario.status = 'inconclusive'
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $test = Invoke-Native 'cargo' "test -p hinomo-desktop --locked --test m2_e2e_real_lama -- --ignored --exact --show-output $($scenario.id)" $childEnv
    $scenario.duration_sec = [math]::Round($timer.Elapsed.TotalSeconds, 3)
    if ($null -eq $test) {
        $scenario.status = 'failed'
        $scenario.notes = 'Cargo could not be started or captured.'
    } else {
        $rawLog = $test.text
        $scenario.evidence.exit_code = $test.exit_code
        try {
            Read-LamaLog $rawLog $scenario
        } catch {
            if ($test.exit_code -ne 0) { $scenario.status = 'failed' }
            $scenario.notes = 'Invalid E2E log format.'
        }
    }
}

$summary = [ordered]@{ passed = 0; failed = 0; skipped = 0; inconclusive = 0; total = 1 }
$summary[$scenario.status] = 1
$report = [ordered]@{
    schema_version = '1.0'
    commit_sha = $sha
    timestamp_utc = $now.ToString('o')
    suite = 'gpu_e2e'
    environment = $environment
    summary = $summary
    scenarios = @($scenario)
}

$markdown = [Collections.Generic.List[string]]::new()
$markdown.Add('# GPU verification')
$markdown.Add('')
$markdown.Add("- UTC: $($report.timestamp_utc)")
$markdown.Add("- Commit: $sha")
$markdown.Add("- Scenario: $($scenario.id) / $($scenario.engine_id) / $($scenario.model_version)")
$markdown.Add("- Status: **$($scenario.status)**")
$markdown.Add("- CUDA used: $($scenario.cuda_used)")
$markdown.Add("- ROCm used: $($scenario.rocm_used)")
$markdown.Add("- Duration (s): $($scenario.duration_sec)")
$markdown.Add("- Notes: $($scenario.notes)")
if ($scenario.skip_reason) { $markdown.Add("- Skip reason: $($scenario.skip_reason)") }
foreach ($section in 'summary', 'environment', 'tools', 'metrics', 'evidence', 'artifact_verification') {
    $values = $scenario[$section]
    if ($section -eq 'tools') { $values = $tools }
    if ($report.Contains($section)) { $values = $report[$section] }
    if ($null -eq $values -or $values.Count -eq 0) { continue }
    $markdown.Add('')
    $markdown.Add("## $section")
    $markdown.Add('')
    foreach ($key in $values.Keys) {
        $value = ConvertTo-Json -InputObject $values[$key] -Depth 10 -Compress
        $markdown.Add("- $key = $value")
    }
}

$files = [ordered]@{
    json = ConvertTo-Json -InputObject $report -Depth 10
    md = $markdown -join [Environment]::NewLine
}
if ($KeepRawLog -and $null -ne $rawLog) {
    $files.log = Sanitize-Text $rawLog
}
foreach ($content in $files.Values) { Assert-NoSensitivePaths $content }

if (![IO.Path]::IsPathRooted($OutputDir)) { $OutputDir = Join-Path $repo $OutputDir }
[void][IO.Directory]::CreateDirectory($OutputDir)
$prefix = 'verification-' + $now.ToString('yyyyMMdd-HHmmss-fffffffZ')
foreach ($extension in $files.Keys) {
    $path = Join-Path $OutputDir "$prefix.$extension"
    $stream = [IO.File]::Open($path, [IO.FileMode]::CreateNew)
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes($files[$extension])
        $stream.Write($bytes, 0, $bytes.Length)
    } finally {
        $stream.Dispose()
    }
}
Write-Output "$prefix $($scenario.status)"
if ($scenario.status -in 'failed', 'inconclusive') { exit 1 }
