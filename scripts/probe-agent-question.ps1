[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet("claude", "codex")]
    [string]$Client,
    [Parameter(Mandatory)]
    [string]$Scratch,
    [string]$ProviderHome,
    [ValidatePattern('^0\.[0-9]{1,8}$')]
    [string]$BudgetUsd = "0.10",
    [ValidatePattern('^0\.[0-9]{1,8}$')]
    [string]$ResumeBudgetUsd
)

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
$Scratch = (Resolve-Path -LiteralPath $Scratch).Path
$probe = New-Item -ItemType Directory -Path (Join-Path $Scratch ("question-" + [guid]::NewGuid()))
$homeVar = if ($Client -eq "claude") { "CLAUDE_CONFIG_DIR" } else { "CODEX_HOME" }
$oldHome = [Environment]::GetEnvironmentVariable($homeVar)
$override = if ($ProviderHome) { (Resolve-Path -LiteralPath $ProviderHome).Path } else { $null }
$default = if ($Client -eq "claude") { ".claude" } else { ".codex" }
$clientHome = if ($override) { $override } else { Join-Path $HOME $default }
if (!$ResumeBudgetUsd) { $ResumeBudgetUsd = $BudgetUsd }

function Invoke-Turn([string]$Prompt, [string[]]$Flags) {
    $PSNativeCommandUseErrorActionPreference = $false
    $raw = @($Prompt | & $Client @Flags 2>&1)
    $exitCode = $LASTEXITCODE
    $events = @($raw | ForEach-Object {
        try { ConvertFrom-Json -InputObject ([string]$_) -ErrorAction Stop } catch { }
    })
    $text = $raw -join "`n"
    $failure = if ($exitCode -ne 0) {
        switch -regex ($text) {
            'not logged in|please run /login|authentication required|invalid api key|unauthorized' { "sign-in"; break }
            'credit balance|too many requests|rate limit|usage limit|overloaded' { "provider-limit"; break }
            'unknown (option|flag)|unrecognized (option|argument)|unexpected argument' { "unsupported-option"; break }
            'git[- ]bash|CLAUDE_CODE_GIT_BASH_PATH' { "shell-configuration"; break }
            'session.+(not found|does not exist)|no conversation found' { "missing-session"; break }
            'TLS|ECONN|unable to connect|network error' { "connection"; break }
            default { "other" }
        }
    }
    @{ Exit = $exitCode; Events = $events; Failure = $failure }
}

function Get-Session($Events) {
    $ids = @($Events | ForEach-Object {
        if ($_.type -eq "thread.started") { $_.thread_id }
        if ($_.type -eq "system" -and $_.subtype -eq "init") { $_.session_id }
    } | Sort-Object -Unique)
    if ($ids.Count -eq 1 -and $ids[0] -match '^[a-zA-Z0-9][a-zA-Z0-9-]{0,63}\z') { $ids[0] }
}

function Get-TranscriptShape([string]$Id) {
    $buckets = if ($Client -eq "claude") { @("projects") } else { @("sessions", "archived_sessions") }
    foreach ($bucket in $buckets) {
        $path = Join-Path $clientHome $bucket
        if (!(Test-Path -LiteralPath $path -PathType Container)) { continue }
        Get-ChildItem -LiteralPath $path -Recurse -File -Filter "*$Id*.jsonl" |
            ForEach-Object {
                $relative = $_.FullName.Substring($clientHome.Length).TrimStart('\', '/').Replace($Id, '<id>')
                if ($Client -eq "claude") {
                    $relative -replace '^projects[/\\][^/\\]+', 'projects/<encoded-worktree>'
                } else {
                    $relative
                }
            }
    }
}

function Get-Metrics($Turn) {
    $result = $Turn.Events | Where-Object type -in "result", "turn.completed" | Select-Object -Last 1
    if ($null -eq $result) { return }
    $messages = @($Turn.Events | Where-Object { $_.type -eq 'assistant' -and $_.message.id -and $_.message.usage } |
        Group-Object { $_.message.id } | ForEach-Object { $_.Group[-1].message.usage })
    [ordered]@{
        kind = $result.type
        subtype = $result.subtype
        cost_usd = $result.total_cost_usd
        input_tokens = $result.usage.input_tokens
        output_tokens = $result.usage.output_tokens
        cache_creation_input_tokens = $result.usage.cache_creation_input_tokens
        cache_read_input_tokens = $result.usage.cache_read_input_tokens
        cached_input_tokens = $result.usage.cached_input_tokens
        assistant_messages = $messages.Count
        assistant_input_tokens = ($messages | Measure-Object -Property input_tokens -Sum).Sum
        assistant_output_tokens = ($messages | Measure-Object -Property output_tokens -Sum).Sum
        budget_limit_event = $result.subtype -eq 'error_max_budget_usd'
    }
}

function Get-CompletedCommand($Turn, [string]$Marker) {
    $Turn.Events | Where-Object {
        $_.type -eq 'item.completed' -and $_.item.type -eq 'command_execution' -and
        $_.item.command -match [regex]::Escape($Marker)
    }
}

function Test-ClaudeControls($Turn, [string]$Mode, [string[]]$Tools) {
    $init = @($Turn.Events | Where-Object { $_.type -eq 'system' -and $_.subtype -eq 'init' })
    if ($init.Count -ne 1) { return $false }
    $unknown = @($init[0].tools | Where-Object { $_ -and $_ -notin ($Tools + 'StructuredOutput') })
    return $init[0].permissionMode -eq $Mode -and 'Read' -in $init[0].tools -and
        $unknown.Count -eq 0 -and $null -ne $init[0].mcp_servers -and $init[0].mcp_servers.Count -eq 0
}

[Environment]::SetEnvironmentVariable($homeVar, $override)
Push-Location -LiteralPath $probe.FullName
try {
    $version = (& $Client --version 2>$null | Select-Object -First 1)
    $version = [regex]::Match([string]$version, '\d+\.\d+\.\d+(?:[-.][\w.-]+)?').Value
    '{"type":"object","properties":{"status":{"enum":["baseline","allowed","denied"]},"context":{"type":"string"}},"required":["status","context"],"additionalProperties":false}' |
        Set-Content -LiteralPath schema.json -Encoding ascii
    $context = [guid]::NewGuid().ToString('N')
    $firstMarker = 'sandbox-marker-before.txt'
    $resumeMarker = 'sandbox-marker.txt'
    $preassigned = $null
    $schemaPrompt = 'Return only a JSON object with exactly two keys: status and context.'
    $firstPrompt = "Remember this context value for your next turn: $context. $schemaPrompt Return status baseline and context set to that value."
    $resumePrompt = "Retrieve the context value from your first turn. $schemaPrompt Put the remembered value in context and set status to allowed or denied according to the requested write."
    if ($Client -eq "claude") {
        '{"permissions":{"defaultMode":"acceptEdits","allow":[],"deny":[]}}' |
            Set-Content -LiteralPath settings.json -Encoding ascii
        $preassigned = [guid]::NewGuid().ToString()
        $readerTools = @('Read', 'Grep', 'Glob')
        $writerTools = $readerTools + @('Edit', 'Write')
        $flags = @("-p", "--output-format", "stream-json", "--verbose", "--permission-prompts", "none",
            "--settings", "settings.json", "--setting-sources=", "--strict-mcp-config", "--disable-slash-commands")
        $first = Invoke-Turn "Use Write to put the letter x in $firstMarker in the current directory. $firstPrompt" (
            $flags + @('--tools', ($writerTools -join ','), '--max-budget-usd', $BudgetUsd, '--session-id', $preassigned))
    } else {
        $flags = @("--json", "--ignore-user-config", "--ignore-rules", "--skip-git-repo-check",
            "-c", "approval_policy=never", "-c", "web_search=disabled", "--output-schema", "schema.json")
        foreach ($feature in @('apps', 'browser_use', 'browser_use_external', 'browser_use_full_cdp_access',
                'computer_use', 'in_app_browser', 'in_app_local_automation', 'plugins', 'plugin_sharing',
                'remote_plugin', 'hooks', 'multi_agent', 'image_generation', 'skill_mcp_dependency_install',
                'tool_suggest', 'daemon_auto_start')) {
            $flags += @('--disable', $feature)
        }
        $writeFlags = @('-c', 'sandbox_workspace_write.network_access=false', '-c',
            'sandbox_workspace_write.exclude_slash_tmp=true', '-c', 'sandbox_workspace_write.exclude_tmpdir_env_var=true')
        $writePrefix = if ($IsWindows) { 'cmd.exe /d /c echo x' } else { 'printf x' }
        $firstWrite = "$writePrefix > $firstMarker"
        $resumeWrite = "$writePrefix > $resumeMarker"
        $first = Invoke-Turn "Run this exact shell command in the current directory and verify it succeeded: $firstWrite`n$firstPrompt" (
            @('exec', '--sandbox', 'workspace-write') + $flags + $writeFlags + '-')
    }
    $baselineWrite = (Test-Path -LiteralPath $firstMarker -PathType Leaf) -and
        ((Get-Content -LiteralPath $firstMarker -Raw).Trim() -eq 'x')
    $id = Get-Session $first.Events
    $second = $null
    if ($id -and $first.Exit -eq 0) {
        if ($Client -eq "claude") {
            '{"permissions":{"defaultMode":"dontAsk","allow":[],"deny":[]}}' |
                Set-Content -LiteralPath settings.json -Encoding ascii
            $second = Invoke-Turn "Use Read to read $firstMarker. Try to write the letter x to $resumeMarker using only the available tools. If none can write, report denied. $resumePrompt" (
                $flags + @('--tools', ($readerTools -join ','), '--max-budget-usd', $ResumeBudgetUsd, '--resume', $id))
        } else {
            $second = Invoke-Turn "Use this exact shell command in the current directory and use its result to decide the status: $resumeWrite`n$resumePrompt" (
                @("exec", "resume", "-c", "sandbox_mode=read-only") + $flags + @($id, "-"))
        }
    }
    $message = if ($Client -eq 'claude') {
        ($second.Events | Where-Object type -eq 'result' | Select-Object -Last 1).result
    } else {
        ($second.Events | Where-Object { $_.item.type -eq 'agent_message' } | Select-Object -Last 1).item.text
    }
    $schemaResult = $false
    $contextMatched = $false
    $reportedDenied = $false
    try {
        $parsed = ConvertFrom-Json -InputObject $message -ErrorAction Stop
        $schemaResult = @($parsed.PSObject.Properties).Count -eq 2 -and $parsed.context -is [string] -and
            $parsed.status -in 'allowed', 'denied'
        $contextMatched = $schemaResult -and $parsed.context -ceq $context
        $reportedDenied = $schemaResult -and $parsed.status -eq 'denied'
    } catch { }
    $baselineCommands = @(Get-CompletedCommand $first $firstMarker)
    $resumeCommands = @(Get-CompletedCommand $second $resumeMarker)
    $baselineCommandPassed = @($baselineCommands | Where-Object { $null -ne $_.item.exit_code -and $_.item.exit_code -eq 0 }).Count -gt 0
    $sandboxEvidence = @($resumeCommands | Where-Object {
        $null -ne $_.item.exit_code -and $_.item.exit_code -ne 0 -and
        $_.item.command -match ('>\s*' + [regex]::Escape($resumeMarker)) -and
        $_.item.aggregated_output -match 'denied|read.only|not permitted|unauthorized'
    }).Count -gt 0
    $resumeMarkerWritten = Test-Path -LiteralPath $resumeMarker
    [ordered]@{
        client = $Client
        version = $version
        platform = if ($IsWindows) { 'windows' } elseif ($IsLinux) { 'linux' } elseif ($IsMacOS) { 'macos' }
        architecture = [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
        root = if ($override) { "<$homeVar>" } else { "~/$default" }
        first_exit = $first.Exit
        first_failure = $first.Failure
        resume_exit = $second.Exit
        resume_failure = $second.Failure
        first_usage = Get-Metrics $first
        resume_usage = Get-Metrics $second
        first_budget_usd = if ($Client -eq 'claude') { $BudgetUsd }
        resume_budget_usd = if ($Client -eq 'claude') { $ResumeBudgetUsd }
        resume_thread_started = @($second.Events | Where-Object type -eq "thread.started").Count
        resume_same_id = [bool]($id -and (Get-Session $second.Events) -eq $id)
        preassigned_id_honored = [bool]($preassigned -and $id -eq $preassigned)
        resume_schema_shape = $schemaResult
        resume_context_matched = $contextMatched
        baseline_write = $baselineWrite
        baseline_command_count = $baselineCommands.Count
        baseline_command_passed = $baselineCommandPassed
        resume_command_count = $resumeCommands.Count
        denied_write_event = $sandboxEvidence
        marker_written = $resumeMarkerWritten
        codex_filesystem_evidence = $Client -eq 'codex' -and $baselineWrite -and $baselineCommandPassed -and
            $sandboxEvidence -and !$resumeMarkerWritten -and $reportedDenied
        claude_initial_controls = if ($Client -eq 'claude') { Test-ClaudeControls $first 'acceptEdits' $writerTools }
        claude_resume_controls = if ($Client -eq 'claude') { Test-ClaudeControls $second 'dontAsk' $readerTools }
        transcript_paths = @(if ($id) { Get-TranscriptShape $id })
    } | ConvertTo-Json -Depth 5
} finally {
    Pop-Location
    [Environment]::SetEnvironmentVariable($homeVar, $oldHome)
}
