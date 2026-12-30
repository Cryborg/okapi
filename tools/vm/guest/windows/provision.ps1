# Run once, at the first logon of the installed Windows: SSH for the bench and
# a machine that stays as it is, then power off. ASCII only: Windows PowerShell
# reads a file without a BOM in the ANSI code page.
param([Parameter(Mandatory)][string]$Marker)

$ErrorActionPreference = 'Stop'

# The host reads this serial port as the machine's console.
$console = [System.IO.Ports.SerialPort]::new('COM1', 115200)
$console.Open()

function Write-Step([string]$Line) { $console.WriteLine($Line) }

function Invoke-Native([string]$Program, [string[]]$Arguments) {
    $output = & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program $Arguments ended with ${LASTEXITCODE}: $output" }
}

function Set-Policy([string]$Path, [string]$Name, [int]$Value) {
    New-Item -Path $Path -Force | Out-Null
    Set-ItemProperty -Path $Path -Name $Name -Value $Value -Type DWord
}

try {
    Write-Step 'updates off, no sleep, passwords that never expire'
    Set-Policy 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' 'NoAutoUpdate' 1
    Invoke-Native 'powercfg' @('/change', 'monitor-timeout-ac', '0')
    Invoke-Native 'powercfg' @('/change', 'standby-timeout-ac', '0')
    Invoke-Native 'powercfg' @('/hibernate', 'off')
    Get-LocalUser | Where-Object Enabled | Set-LocalUser -PasswordNeverExpires $true

    Write-Step 'OpenSSH server'
    Add-WindowsCapability -Online -Name 'OpenSSH.Server~~~~0.0.1.0' | Out-Null
    # Starting it once creates its directory and its host keys.
    Start-Service sshd
    Set-Service sshd -StartupType Automatic
    # The rule Windows adds itself leaves out public networks, QEMU's among them.
    New-NetFirewallRule -Name 'okapi-vm-ssh' -DisplayName 'okapi-vm SSH' -Direction Inbound `
        -Protocol TCP -LocalPort 22 -Action Allow | Out-Null
    New-ItemProperty -Path 'HKLM:\SOFTWARE\OpenSSH' -Name DefaultShell -PropertyType String -Force `
        -Value "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" | Out-Null

    # Administrators share this file, which sshd ignores unless only they and SYSTEM (by SID) can write it.
    $keys = "$env:ProgramData\ssh\administrators_authorized_keys"
    Copy-Item -Path (Join-Path $PSScriptRoot 'authorized_keys') -Destination $keys
    Invoke-Native 'icacls' @($keys, '/inheritance:r', '/grant', '*S-1-5-32-544:F', '/grant', '*S-1-5-18:F')

    # Until then the evaluation counts as expired. Here and not at each start:
    # its 90 days are the image's.
    Write-Step 'activation of the evaluation'
    Get-CimInstance SoftwareLicensingProduct -Filter 'PartialProductKey is not null' |
        Invoke-CimMethod -MethodName Activate | Out-Null

    Write-Step $Marker
} catch {
    Write-Step "FAILED: $_ $($_.InvocationInfo.PositionMessage)"
} finally {
    $console.Close()
    Stop-Computer -Force
}
