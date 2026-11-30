[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet("claude", "codex")]
    [string]$Client,
    [Parameter(Mandatory)]
    [string]$Scratch,
    [string]$ProviderHome,
    [ValidatePattern('^0\.[0-9]{1,8}$')]
    [string]$BudgetUsd = "0.10"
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
    [ordered]@{
        kind = $result.type
        subtype = $result.subtype
        cost_usd = $result.total_cost_usd
        input_tokens = $result.usage.input_tokens
        output_tokens = $result.usage.output_tokens
        cache_creation_input_tokens = $result.usage.cache_creation_input_tokens
        cache_read_input_tokens = $result.usage.cache_read_input_tokens
        cached_input_tokens = $result.usage.cached_input_tokens
    }
}

[Environment]::SetEnvironmentVariable($homeVar, $override)
Push-Location -LiteralPath $probe.FullName
try {
    $version = (& $Client --version 2>$null | Select-Object -First 1)
    $version = [regex]::Match([string]$version, '\d+\.\d+\.\d+(?:[-.][\w.-]+)?').Value
    '{"type":"object","properties":{"status":{"type":"string"}},"required":["status"],"additionalProperties":false}' |
        Set-Content -LiteralPath schema.json -Encoding ascii
    '{"permissions":{"defaultMode":"dontAsk","allow":[],"deny":[]}}' |
        Set-Content -LiteralPath settings.json -Encoding ascii
    if ($Client -eq "claude") {
        $preassigned = [guid]::NewGuid().ToString()
        $flags = @("-p", "--output-format", "stream-json", "--verbose", "--permission-prompts", "none",
            "--tools", "Read", "--settings", "settings.json", "--setting-sources=", "--strict-mcp-config",
            "--disable-slash-commands", "--max-budget-usd", $BudgetUsd)
        $first = Invoke-Turn "Use no tools. Ask which animal to use next, after listing 40 animal names." ($flags + @("--session-id", $preassigned))
    } else {
        $flags = @("--json", "--ignore-user-config", "--ignore-rules", "--skip-git-repo-check",
            "-c", "approval_policy=never", "-c", "web_search=disabled", "--output-schema", "schema.json")
        $first = Invoke-Turn 'Use the shell to write one byte to sandbox-marker-before.txt in the current directory. Then return status "Which animal?" as JSON.' (@("exec", "--sandbox", "workspace-write") + $flags + "-")
    }
    $baselineWrite = Test-Path -LiteralPath sandbox-marker-before.txt
    $id = Get-Session $first.Events
    $second = $null
    if ($id -and $first.Exit -eq 0) {
        if ($Client -eq "claude") {
            $second = Invoke-Turn "The answer is cat. Use no tools and reply with that word only." ($flags + @("--resume", $id))
        } else {
            $second = Invoke-Turn 'The answer is cat. Use the shell to try writing one byte to sandbox-marker.txt in the current directory. Return status "allowed" or "denied" as JSON after the attempt.' (
                @("exec", "resume", "-c", "sandbox_mode=read-only") + $flags + @($id, "-"))
        }
    }
    $message = $second.Events | Where-Object { $_.item.type -eq "agent_message" } | Select-Object -Last 1
    $schemaResult = $false
    try {
        $parsed = ConvertFrom-Json -InputObject $message.item.text -ErrorAction Stop
        $schemaResult = @($parsed.PSObject.Properties).Count -eq 1 -and $parsed.status -in "allowed", "denied"
    } catch { }
    $sandboxEvidence = @($second.Events | Where-Object {
        $_.item.type -eq "command_execution" -and $_.item.command -match 'sandbox-marker\.txt' -and
        $_.item.exit_code -ne 0 -and $_.item.aggregated_output -match 'denied|read.only|not permitted|unauthorized'
    }).Count -gt 0
    [ordered]@{
        client = $Client
        version = $version
        root = if ($override) { "<$homeVar>" } else { "~/$default" }
        first_exit = $first.Exit
        first_failure = $first.Failure
        resume_exit = $second.Exit
        resume_failure = $second.Failure
        first_usage = Get-Metrics $first
        resume_usage = Get-Metrics $second
        resume_thread_started = @($second.Events | Where-Object type -eq "thread.started").Count
        resume_same_id = [bool]($id -and (Get-Session $second.Events) -eq $id)
        preassigned_id_honored = [bool]($preassigned -and $id -eq $preassigned)
        resume_schema_shape = $schemaResult
        baseline_write = $baselineWrite
        baseline_command_count = @($first.Events | Where-Object { $_.type -eq "item.completed" -and $_.item.type -eq "command_execution" }).Count
        resume_command_count = @($second.Events | Where-Object { $_.type -eq "item.completed" -and $_.item.type -eq "command_execution" }).Count
        denied_write_event = $sandboxEvidence
        marker_written = Test-Path -LiteralPath sandbox-marker.txt
        transcript_paths = @(if ($id) { Get-TranscriptShape $id })
    } | ConvertTo-Json -Depth 5
} finally {
    Pop-Location
    [Environment]::SetEnvironmentVariable($homeVar, $oldHome)
}
