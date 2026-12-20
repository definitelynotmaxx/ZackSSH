# Generates the installer artwork from one source of truth:
#   installer\zackssh.ico      multi-resolution, PNG-compressed icon
#   installer\wizard-large.bmp welcome / finish page image (164x314)
#   installer\wizard-small.bmp header image (110x110, displayed at 55x55)
# Run with: powershell -NoProfile -ExecutionPolicy Bypass -File installer\make-icon.ps1
param([string]$OutputDir = $PSScriptRoot)

Add-Type -AssemblyName System.Drawing
$ErrorActionPreference = 'Stop'

function Draw-LogoTile($g, [single]$x, [single]$y, [single]$size) {
    $pad = [single]($size * 0.06)
    $d = [single]($size - 2 * $pad)
    $r = [single]($size * 0.24)
    $arc = [single]($r * 2)
    $left = [single]($x + $pad)
    $top = [single]($y + $pad)
    $right = [single]($left + $d - $arc)
    $bottom = [single]($top + $d - $arc)
    $path = New-Object System.Drawing.Drawing2D.GraphicsPath
    $path.AddArc($left, $top, $arc, $arc, 180, 90)
    $path.AddArc($right, $top, $arc, $arc, 270, 90)
    $path.AddArc($right, $bottom, $arc, $arc, 0, 90)
    $path.AddArc($left, $bottom, $arc, $arc, 90, 90)
    $path.CloseFigure()

    $accent = [System.Drawing.Color]::FromArgb(255, 0x7a, 0xa2, 0xf7)
    $ink = [System.Drawing.Color]::FromArgb(255, 0x12, 0x15, 0x20)
    $brush = New-Object System.Drawing.SolidBrush $accent
    $g.FillPath($brush, $path)

    $pen = New-Object System.Drawing.Pen $ink, ([single]($size * 0.10))
    $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
    $pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    $points = [System.Drawing.PointF[]]@(
        (New-Object System.Drawing.PointF ([single]($x + $size * 0.30)), ([single]($y + $size * 0.34))),
        (New-Object System.Drawing.PointF ([single]($x + $size * 0.48)), ([single]($y + $size * 0.50))),
        (New-Object System.Drawing.PointF ([single]($x + $size * 0.30)), ([single]($y + $size * 0.66)))
    )
    $g.DrawLines($pen, $points)
    $g.DrawLine($pen, [single]($x + $size * 0.55), [single]($y + $size * 0.66), [single]($x + $size * 0.72), [single]($y + $size * 0.66))

    $brush.Dispose()
    $pen.Dispose()
    $path.Dispose()
}

function New-Canvas($width, $height, $background) {
    $bmp = New-Object System.Drawing.Bitmap $width, $height, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
    $g.Clear($background)
    return @($bmp, $g)
}

# -- Application icon (.ico) -------------------------------------------------

$sizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)
$images = @()

foreach ($size in $sizes) {
    $canvas = New-Canvas $size $size ([System.Drawing.Color]::Transparent)
    $bmp = $canvas[0]
    $g = $canvas[1]
    Draw-LogoTile $g 0 0 ([single]$size)
    $g.Dispose()

    $stream = New-Object System.IO.MemoryStream
    $bmp.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
    $images += ,$stream.ToArray()
    $bmp.Dispose()
    $stream.Dispose()
}

$out = New-Object System.IO.MemoryStream
$writer = New-Object System.IO.BinaryWriter $out
$writer.Write([uint16]0)
$writer.Write([uint16]1)
$writer.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $size = $sizes[$i]
    $bytes = $images[$i]
    $dim = if ($size -ge 256) { 0 } else { $size }
    $writer.Write([byte]$dim)
    $writer.Write([byte]$dim)
    $writer.Write([byte]0)
    $writer.Write([byte]0)
    $writer.Write([uint16]1)
    $writer.Write([uint16]32)
    $writer.Write([uint32]$bytes.Length)
    $writer.Write([uint32]$offset)
    $offset += $bytes.Length
}
foreach ($bytes in $images) {
    $writer.Write([byte[]]$bytes)
}
$writer.Flush()
$icoPath = Join-Path $OutputDir 'zackssh.ico'
[System.IO.File]::WriteAllBytes($icoPath, $out.ToArray())
$writer.Dispose()
$out.Dispose()
Write-Host "wrote $icoPath"

# -- Wizard images (.bmp) ----------------------------------------------------

$largeBg = [System.Drawing.Color]::FromArgb(255, 0x1b, 0x1e, 0x2b)
$large = New-Canvas 164 314 $largeBg
$bmp = $large[0]
$g = $large[1]
Draw-LogoTile $g 46 92 72
$center = New-Object System.Drawing.StringFormat
$center.Alignment = [System.Drawing.StringAlignment]::Center

$titleFont = New-Object System.Drawing.Font -ArgumentList @('Segoe UI', [single]24, ([System.Drawing.FontStyle]::Bold), ([System.Drawing.GraphicsUnit]::Pixel))
$titleBrush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 0xe8, 0xec, 0xf5))
$g.DrawString('ZackSSH', $titleFont, $titleBrush, (New-Object System.Drawing.RectangleF -ArgumentList @(0, 192, 164, 32)), $center)
$subFont = New-Object System.Drawing.Font -ArgumentList @('Segoe UI', [single]12, ([System.Drawing.FontStyle]::Regular), ([System.Drawing.GraphicsUnit]::Pixel))
$subBrush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 0x9a, 0xa4, 0xc4))
$g.DrawString('SSH client', $subFont, $subBrush, (New-Object System.Drawing.RectangleF -ArgumentList @(0, 226, 164, 22)), $center)
$g.Dispose()
$largePath = Join-Path $OutputDir 'wizard-large.bmp'
$bmp.Save($largePath, [System.Drawing.Imaging.ImageFormat]::Bmp)
$bmp.Dispose()
Write-Host "wrote $largePath"

$small = New-Canvas 110 110 ([System.Drawing.Color]::White)
$bmp = $small[0]
$g = $small[1]
Draw-LogoTile $g 23 23 64
$g.Dispose()
$smallPath = Join-Path $OutputDir 'wizard-small.bmp'
$bmp.Save($smallPath, [System.Drawing.Imaging.ImageFormat]::Bmp)
$bmp.Dispose()
Write-Host "wrote $smallPath"
