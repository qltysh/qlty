# Loads only the telemetry functions of install.ps1, with an Invoke-RestMethod that keeps
# the event instead of sending it.

$ErrorActionPreference = "Stop"

$installer = Join-Path $PSScriptRoot "install.ps1"
$ast = [System.Management.Automation.Language.Parser]::ParseFile($installer, [ref]$null, [ref]$null)
$names = @("Test-Sends-Usage-Data", "Get-Install-Source", "Send-Installed-Event")
$ast.FindAll({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $true) |
    Where-Object { $names -contains $_.Name } |
    ForEach-Object { . ([scriptblock]::Create($_.Extent.Text)) }

function Invoke-RestMethod($Uri, $Method, $Headers, $Body) {
    $script:Sent = $Body | ConvertFrom-Json
}

function Get-Sent-Event($Telemetry, $Source) {
    $script:Sent = $null
    $Env:QLTY_TELEMETRY = $Telemetry
    $Env:QLTY_INSTALL_SOURCE = $Source
    Send-Installed-Event
    return $script:Sent
}

function Assert-Equal($Expected, $Actual, $Message) {
    if ($Expected -ne $Actual) {
        throw "FAILED: $Message. Expected '$Expected', got '$Actual'"
    }
}

$Env:CI = $null
$Env:AWS_EXECUTION_ENV = $null

$event_sent = Get-Sent-Event $null $null
Assert-Equal "CLI Installed" $event_sent.event "event sent by default"
Assert-Equal "false" $event_sent.properties.CI "CI when it is not set"
Assert-Equal "LOCAL" $event_sent.properties.Environment "environment when it is not set"
Assert-Equal $null $event_sent.properties."Install Source" "source when it is not set"

Assert-Equal "docs" (Get-Sent-Event $null "docs").properties."Install Source" "known source"
Assert-Equal "other" (Get-Sent-Event $null "private").properties."Install Source" "unknown source"
Assert-Equal $null (Get-Sent-Event "off" $null) "QLTY_TELEMETRY=off"
Assert-Equal $null (Get-Sent-Event "errors" $null) "QLTY_TELEMETRY=errors"

Write-Output "All telemetry checks passed"
