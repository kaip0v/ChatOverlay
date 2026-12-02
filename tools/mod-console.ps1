[CmdletBinding()]
param(
    [string]$BaseUrl = ""
)

[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8

$rootDir = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($BaseUrl)) {
    $epFile = Join-Path $rootDir ".endpoints.env"
    if (Test-Path $epFile) {
        foreach ($line in Get-Content $epFile) {
            if ($line -match '^\s*CHATOVERLAY_API_BASE\s*=\s*(.+?)\s*$') {
                $BaseUrl = $Matches[1].Trim()
                break
            }
        }
    }
    if ([string]::IsNullOrWhiteSpace($BaseUrl)) {
        $BaseUrl = if ($env:CHATOVERLAY_API_BASE) { $env:CHATOVERLAY_API_BASE } else { "http://127.0.0.1:8080" }
    }
}
$keyFile = Join-Path $rootDir ".admin.key"

if (Test-Path $keyFile) {
    $AdminKey = (Get-Content $keyFile -Raw).Trim()
} else {
    $AdminKey = ""
}

if ([string]::IsNullOrWhiteSpace($AdminKey)) {
    Write-Host "Файл .admin.key не найден в корне проекта." -ForegroundColor Yellow
    $AdminKey = (Read-Host "Введите ADMIN_API_KEY (сохранится локально в .admin.key, файл в .gitignore)").Trim()
    if ([string]::IsNullOrWhiteSpace($AdminKey)) {
        Write-Host "Ключ пустой, выход." -ForegroundColor Red
        exit 1
    }
    Set-Content -Path $keyFile -Value $AdminKey -Encoding UTF8 -NoNewline
}

$Headers = @{
    "X-Admin-Key"  = $AdminKey
    "Content-Type" = "application/json; charset=utf-8"
}

function Invoke-ModApi {
    param(
        [string]$Method,
        [string]$Path,
        $Body = $null
    )
    $uri = "$BaseUrl$Path"
    $params = @{
        Method  = $Method
        Uri     = $uri
        Headers = $Headers
    }
    if ($null -ne $Body) {
        $params["Body"] = ([System.Text.Encoding]::UTF8.GetBytes(($Body | ConvertTo-Json -Depth 5)))
    }
    return Invoke-RestMethod @params
}

function Ban-ByRobloxId {
    $extId = (Read-Host "Введите Roblox User ID (число)").Trim()
    if ([string]::IsNullOrWhiteSpace($extId)) { return }
    $reason = (Read-Host "Причина бана [Нарушение правил чата]").Trim()
    if ([string]::IsNullOrWhiteSpace($reason)) { $reason = "Нарушение правил чата" }
    $durRaw = (Read-Host "Срок в часах (24 / 168 / пусто = навсегда)").Trim()
    $hours = $null
    if ($durRaw -match '^\d+$') { $hours = [int64]$durRaw }

    try {
        $res = Invoke-ModApi -Method "POST" -Path "/api/admin/ban" -Body @{
            report_id        = $null
            target_user_id   = $null
            external_user_id = $extId
            reason           = $reason
            duration_hours   = $hours
            ban_ip           = $true
            ban_hwid         = $true
            ban_external_id  = $true
        }
        Write-Host "Забанен! ban_id=$($res.ban_id)" -ForegroundColor Green
    } catch {
        Write-Host "Ошибка бана: $($_.Exception.Message)" -ForegroundColor Red
    }
}

function Manage-ActiveBans {
    try {
        $bans = @(Invoke-ModApi -Method "GET" -Path "/api/admin/bans")
    } catch {
        Write-Host "Ошибка загрузки банов: $($_.Exception.Message)" -ForegroundColor Red
        return
    }
    if ($bans.Count -eq 0) {
        Write-Host "Активных блокировок нет." -ForegroundColor Gray
        return
    }
    for ($i = 0; $i -lt $bans.Count; $i++) {
        $b = $bans[$i]
        $flags = @()
        if ($b.external_user_id) { $flags += "RobloxID:$($b.external_user_id)" }
        if ($b.has_ip) { $flags += "IP" }
        if ($b.has_hwid) { $flags += "HWID" }
        Write-Host "[$($i+1)] $($flags -join ' | ') — $($b.reason)" -ForegroundColor Cyan
    }
    $pick = (Read-Host "Введите номер для разбана (или Enter чтобы вернуться)").Trim()
    if ($pick -match '^\d+$') {
        $idx = [int]$pick - 1
        if ($idx -ge 0 -and $idx -lt $bans.Count) {
            $id = $bans[$idx].id
            try {
                Invoke-ModApi -Method "POST" -Path "/api/admin/bans/$id/revoke" | Out-Null
                Write-Host "Бан снят." -ForegroundColor Green
            } catch {
                Write-Host "Ошибка разбана: $($_.Exception.Message)" -ForegroundColor Red
            }
        }
    }
}

function Manage-Verification {
    $extId = (Read-Host "Введите Roblox User ID").Trim()
    if ([string]::IsNullOrWhiteSpace($extId)) { return }
    $mode = (Read-Host "[1] Выдать галочку | [2] Снять галочку").Trim()
    try {
        if ($mode -eq "2") {
            Invoke-ModApi -Method "POST" -Path "/api/admin/unverify" -Body @{
                user_id = $null; external_user_id = $extId; note = $null
            } | Out-Null
            Write-Host "Галочка снята для Roblox ID $extId." -ForegroundColor Yellow
        } else {
            Invoke-ModApi -Method "POST" -Path "/api/admin/verify" -Body @{
                user_id = $null; external_user_id = $extId; note = "mod-console"
            } | Out-Null
            Write-Host "Галочка выдана для Roblox ID $extId." -ForegroundColor Green
        }
    } catch {
        Write-Host "Ошибка: $($_.Exception.Message)" -ForegroundColor Red
    }
}

Write-Host "=== ChatOverlay Mod Console ($BaseUrl) ===" -ForegroundColor Cyan

while ($true) {
    try {
        $reports = @(Invoke-ModApi -Method "GET" -Path "/api/admin/reports")
    } catch {
        Write-Host "Ошибка подключения: $($_.Exception.Message)" -ForegroundColor Red
        $act = (Read-Host "[R] Повторить | [K] Сменить ключ | [Q] Выход").Trim().ToLower()
        if ($act -eq "k") {
            $AdminKey = (Read-Host "Новый ADMIN_API_KEY").Trim()
            $Headers["X-Admin-Key"] = $AdminKey
            Set-Content -Path $keyFile -Value $AdminKey -Encoding UTF8 -NoNewline
            continue
        } elseif ($act -eq "q") {
            break
        }
        continue
    }

    Write-Host "`nОткрытых репортов: $($reports.Count)" -ForegroundColor Yellow
    if ($reports.Count -eq 0) {
        $cmd = (Read-Host "[M] Бан по Roblox ID | [V] Галочка по ID | [B] Активные баны | [R] Обновить | [Q] Выход").Trim().ToLower()
        switch ($cmd) {
            "m" { Ban-ByRobloxId }
            "v" { Manage-Verification }
            "b" { Manage-ActiveBans }
            "q" { return }
            default { continue }
        }
        continue
    }

    for ($i = 0; $i -lt $reports.Count; $i++) {
        $r = $reports[$i]
        Write-Host "--------------------------------------------------" -ForegroundColor DarkGray
        $extLabel = if ($r.target_external_user_id) { $r.target_external_user_id } else { "—" }
        Write-Host ("[{0}/{1}] Нарушитель: {2} | Roblox ID: {3}" -f ($i + 1), $reports.Count, $r.target_username, $extLabel) -ForegroundColor Red
        Write-Host ("Комната: {0} | Жалоба от {1}: {2}" -f $r.room_id, $r.reporter_username, $r.reason) -ForegroundColor Gray
        Write-Host ("Сообщение: {0}" -f $r.message_text) -ForegroundColor White
        if ($r.context -and $r.context.Count -gt 0) {
            Write-Host "Контекст:" -ForegroundColor DarkGray
            foreach ($c in $r.context) {
                $cExt = if ($c.external_user_id) { $c.external_user_id } else { "—" }
                Write-Host ("  {0} ({1}): {2}" -f $c.author_display_name, $cExt, $c.text) -ForegroundColor DarkGray
            }
        }

        $choice = (Read-Host "[1] Бан 24ч | [2] Бан 7д | [3] Бан навсегда | [D] Отклонить | [M] Бан по Roblox ID | [B] Баны | [N] Далее | [Q] Выход").Trim().ToLower()
        switch ($choice) {
            "1" {
                Invoke-ModApi -Method "POST" -Path "/api/admin/ban" -Body @{
                    report_id = $r.id; target_user_id = $r.target_user_id; external_user_id = $null;
                    reason = $r.reason; duration_hours = 24; ban_ip = $true; ban_hwid = $true; ban_external_id = $true
                } | Out-Null
                Write-Host "Выдан бан на 24ч (ID+IP+HWID)." -ForegroundColor Green
            }
            "2" {
                Invoke-ModApi -Method "POST" -Path "/api/admin/ban" -Body @{
                    report_id = $r.id; target_user_id = $r.target_user_id; external_user_id = $null;
                    reason = $r.reason; duration_hours = 168; ban_ip = $true; ban_hwid = $true; ban_external_id = $true
                } | Out-Null
                Write-Host "Выдан бан на 7д (ID+IP+HWID)." -ForegroundColor Green
            }
            "3" {
                Invoke-ModApi -Method "POST" -Path "/api/admin/ban" -Body @{
                    report_id = $r.id; target_user_id = $r.target_user_id; external_user_id = $null;
                    reason = $r.reason; duration_hours = $null; ban_ip = $true; ban_hwid = $true; ban_external_id = $true
                } | Out-Null
                Write-Host "Выдан перманентный бан (ID+IP+HWID)." -ForegroundColor Green
            }
            "d" {
                Invoke-ModApi -Method "POST" -Path "/api/admin/reports/$($r.id)/dismiss" | Out-Null
                Write-Host "Репорт отклонён." -ForegroundColor Gray
            }
            "m" { Ban-ByRobloxId }
            "b" { Manage-ActiveBans }
            "q" { return }
            default { }
        }
    }
}
