# Makes the panel's letters from the bundled DejaVu Sans Mono Bold font, one file a size.
# (<size>.bin: cell width and height as two little-endian u16, then for the characters 32 to 126 a
# cell each, a byte of coverage a pixel). '*' holds the dot between a line's parts (U+2022) and '^'
# the multiplication sign (U+00D7). Run it again only to change the font or the sizes:
#   powershell -ExecutionPolicy Bypass -File Make-PanelFont.ps1
# ASCII only (PowerShell 5.1 reads a script without BOM as ANSI).
param([string]$Out = $PSScriptRoot,
      [string]$FontFile = (Join-Path $PSScriptRoot 'DejaVuSansMono-Bold.ttf'),
      [int[]]$Sizes = @(17, 20, 22, 30, 46))
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$privateFonts = New-Object System.Drawing.Text.PrivateFontCollection
$privateFonts.AddFontFile((Resolve-Path -LiteralPath $FontFile).Path)
$format = [System.Drawing.StringFormat]::GenericTypographic.Clone()
$format.FormatFlags = $format.FormatFlags -bor [System.Drawing.StringFormatFlags]::MeasureTrailingSpaces
foreach ($px in $Sizes) {
    $font = New-Object System.Drawing.Font($privateFonts.Families[0], $px, [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Pixel)
    $probe = New-Object System.Drawing.Bitmap 8, 8
    $g = [System.Drawing.Graphics]::FromImage($probe)
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    $wide = [int][Math]::Ceiling($g.MeasureString('MMMMMMMMMM', $font, 10000, $format).Width / 10)
    $high = [int][Math]::Ceiling($font.GetHeight($g))
    $g.Dispose()
    $bytes = New-Object System.Collections.Generic.List[byte]
    $bytes.AddRange([BitConverter]::GetBytes([uint16]$wide))
    $bytes.AddRange([BitConverter]::GetBytes([uint16]$high))
    foreach ($code in 32..126) {
        $char = [char]$code
        if ($code -eq 42) { $char = [char]0x2022 }
        if ($code -eq 94) { $char = [char]0x00D7 }
        $cell = New-Object System.Drawing.Bitmap $wide, $high
        $g = [System.Drawing.Graphics]::FromImage($cell)
        $g.Clear([System.Drawing.Color]::Black)
        $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
        $g.DrawString([string]$char, $font, [System.Drawing.Brushes]::White, 0, 0, $format)
        $g.Dispose()
        for ($y = 0; $y -lt $high; $y++) {
            for ($x = 0; $x -lt $wide; $x++) { $bytes.Add($cell.GetPixel($x, $y).G) }
        }
        $cell.Dispose()
    }
    [System.IO.File]::WriteAllBytes((Join-Path $Out "$px.bin"), $bytes.ToArray())
    "$px.bin: cells $wide x $high"
}
