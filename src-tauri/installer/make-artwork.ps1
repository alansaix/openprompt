# Generates the NSIS installer artwork from the app icon.
#
# NSIS needs BMP, at fixed sizes it does not scale: the header strip is 150x57
# and the welcome/finish sidebar is 164x314. They are committed next to this
# script so a build never depends on running it; re-run it after changing
# icons/icon.png.
#
#   pwsh -File src-tauri/installer/make-artwork.ps1

Add-Type -AssemblyName System.Drawing

$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$logoPath = Join-Path $here '..\icons\icon.png'
$logo = [System.Drawing.Image]::FromFile((Resolve-Path $logoPath).Path)

# Software mark sits on the same matte charcoal as the dock tile.
$black = [System.Drawing.Color]::FromArgb(0x2C, 0x2C, 0x2E)
$white = [System.Drawing.Color]::White

function New-Canvas([int]$w, [int]$h) {
    # 24bpp, no alpha: NSIS renders BMPs opaquely and an alpha channel only
    # invites the black-box artefact around the logo.
    $bmp = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    return @($bmp, $g)
}

function Draw-Logo($g, [int]$x, [int]$y, [int]$size) {
    $g.DrawImage($logo, (New-Object System.Drawing.Rectangle($x, $y, $size, $size)))
}

# -- sidebar: 164x314, the welcome and finish pages ---------------------------
$c = New-Canvas 164 314
$bmp, $g = $c[0], $c[1]
$g.Clear($black)
Draw-Logo $g 38 72 88

$ink = New-Object System.Drawing.SolidBrush($white)
$font = New-Object System.Drawing.Font('Segoe UI Semibold', 15, [System.Drawing.FontStyle]::Regular)
$fmt = New-Object System.Drawing.StringFormat
$fmt.Alignment = 'Center'
$g.DrawString('OpenPrompt', $font, $ink, (New-Object System.Drawing.RectangleF(0, 196, 164, 30)), $fmt)

$small = New-Object System.Drawing.Font('Segoe UI', 8)
$faint = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(220, 255, 255, 255))
$g.DrawString('Capture prompts from', $small, $faint, (New-Object System.Drawing.RectangleF(0, 226, 164, 18)), $fmt)
$g.DrawString('your AI IDEs', $small, $faint, (New-Object System.Drawing.RectangleF(0, 240, 164, 18)), $fmt)

$bmp.Save((Join-Path $here 'sidebar.bmp'), [System.Drawing.Imaging.ImageFormat]::Bmp)
$g.Dispose(); $bmp.Dispose()

# -- header: 150x57, the strip on every other page ----------------------------
# White, because NSIS draws it against the dialog's own white header band.
$c = New-Canvas 150 57
$bmp, $g = $c[0], $c[1]
$g.Clear($white)
Draw-Logo $g 100 8 41
$bmp.Save((Join-Path $here 'header.bmp'), [System.Drawing.Imaging.ImageFormat]::Bmp)
$g.Dispose(); $bmp.Dispose()

$logo.Dispose()
Get-ChildItem (Join-Path $here '*.bmp') | ForEach-Object { "{0}  {1} bytes" -f $_.Name, $_.Length }
