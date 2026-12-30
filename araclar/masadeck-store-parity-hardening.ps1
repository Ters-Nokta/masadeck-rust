$ErrorActionPreference = 'Stop'
$projectRoot = (Get-Location).Path
$storeFile = Join-Path $projectRoot 'rust\src\store.rs'
if (-not (Test-Path -LiteralPath $storeFile)) {
    throw "rust\src\store.rs bulunamadi. Once masadeck-main proje kokune girin."
}

$content = [System.IO.File]::ReadAllText($storeFile)
$changed = $false

# Node store.js uses JSON.stringify(value, null, 1), which has no trailing newline.
$newlinePattern = "(?m)^\s*output\.push\(b'\\n'\);\r?\n"
$withoutTrailingNewline = [regex]::Replace($content, $newlinePattern, '')
if ($withoutTrailingNewline -ne $content) {
    $content = $withoutTrailingNewline
    $changed = $true
}

# Node flush() writes pending state first and config second. Keep Rust's helper order aligned.
$flushPattern = '(?m)^\s*persist_json_with_backup\(&self\.data_dir\.join\("config\.json"\), &self\.config\)\?;\r?\n\s*persist_json_with_backup\(&self\.data_dir\.join\("state\.json"\), &self\.state\)'
$flushReplacement = @'
        persist_json_with_backup(&self.data_dir.join("state.json"), &self.state)?;
        persist_json_with_backup(&self.data_dir.join("config.json"), &self.config)
'@
$flushRegex = [regex]::new($flushPattern)
$updatedFlush = $flushRegex.Replace($content, $flushReplacement, 1)
if ($updatedFlush -ne $content) {
    $content = $updatedFlush
    $changed = $true
}

$testName = 'snapshot_serialization_matches_node_json_stringify_indent_one_without_trailing_newline'
if (-not $content.Contains($testName)) {
    $marker = '    fn serialize_snapshot_for_test(value: &Value) -> Vec<u8> {'
    if (-not $content.Contains($marker)) {
        throw 'Test ekleme noktasi bulunamadi; dosya beklenen Store patch surumunde degil.'
    }
    $test = @'
    #[test]
    fn snapshot_serialization_matches_node_json_stringify_indent_one_without_trailing_newline() {
        let value = json!({"theme":"kagit","nested":{"enabled":true},"items":[1,2]});
        let bytes = super::serialize_snapshot(&value).unwrap();
        let expected = b"{\n \"items\": [\n  1,\n  2\n ],\n \"nested\": {\n  \"enabled\": true\n },\n \"theme\": \"kagit\"\n}";
        assert_eq!(bytes, expected);
        assert_ne!(bytes.last(), Some(&b'\n'));
    }

'@
    $content = $content.Replace($marker, $test + $marker)
    $changed = $true
}

if ($changed) {
    $backup = "$storeFile.before-parity-$(Get-Date -Format 'yyyyMMdd-HHmmss').bak"
    Copy-Item -LiteralPath $storeFile -Destination $backup
    [System.IO.File]::WriteAllText($storeFile, $content, [System.Text.UTF8Encoding]::new($false))
    Write-Host "Store parity duzeltmeleri uygulandi. Yedek: $backup" -ForegroundColor Green
} else {
    Write-Host 'Store parity duzeltmeleri zaten uygulanmis; dosya degistirilmedi.' -ForegroundColor Yellow
}

# Structural validation before the user compiles.
$check = [System.IO.File]::ReadAllText($storeFile)
if ($check -match "output\.push\(b'\\n'\);") { throw 'serialize_snapshot hala sondaki newline baytini ekliyor.' }
if (-not $check.Contains($testName)) { throw 'JSON serialization parity testi eklenemedi.' }
Write-Host 'Kaynak kontrolu tamamlandi. Simdi cargo test ve cargo build --release calistirin.' -ForegroundColor Cyan
