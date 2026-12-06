# Generates the installer artwork - NSIS and WiX - around the app icon.
#
#   NSIS  header strip 150x57, welcome/finish sidebar 164x314 at 100%
#   WiX   banner 493x58, welcome/finish dialog 493x312
#
# Logo only, no words. Text drawn into a bitmap is resampled whenever the
# window is scaled and blurs; the name and tagline are the installer's own
# window text instead (MUI_WELCOMEPAGE_TEXT in hooks.nsh, the page titles).
#
# The NSIS sidebar comes once per display scale, sidebar-<pct>.bmp, because the
# installer is per-monitor DPI aware and its dialog grows with the scale.
# hooks.nsh picks the one for the monitor and shows it 1:1, centred, so the logo
# is never stretched. The MSI has no such hook; its bitmaps stay 100% only.
#
# The outputs are committed next to this script so a build never depends on
# running it. The logos are committed too, each at exactly the size it is
# placed at, so nothing is resampled here: logo-44/88 as the old icon generator
# drew them, logo-110/132/154/176 downsampled once (Lanczos) from the 256px
# frame of icons/icon.ico, the same tile.
#
# Every piece sits on white, like the dialog around it, so the icon tile reads
# the same on every page - welcome, install, finish and uninstall - rather than
# dark on some and light on others.
#
#   npm run icons:win

Add-Type -AssemblyName System.Drawing

$here = Split-Path -Parent $MyInvocation.MyCommand.Path

$white = [System.Drawing.Color]::White

function Open-Logo([int]$size) {
    $path = Join-Path $here "logo-$size.png"
    if (-not (Test-Path $path)) { throw "missing $path" }
    return [System.Drawing.Image]::FromFile((Resolve-Path $path).Path)
}
$logo44 = Open-Logo 44
$logo88 = Open-Logo 88

function New-Canvas([int]$w, [int]$h, $color) {
    # 24bpp, no alpha: both installers render BMPs opaquely, and an alpha
    # channel only invites a black box around the logo.
    $bmp = New-Object System.Drawing.Bitmap($w, $h, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.Clear($color)
    $g.SmoothingMode = 'AntiAlias'
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    return @($bmp, $g)
}

function Draw-Logo($g, $logo, [int]$x, [int]$y) {
    # 1:1. The logo was rendered for this exact size, so filtering here could
    # only soften it.
    $g.InterpolationMode = 'NearestNeighbor'
    $g.PixelOffsetMode = 'Half'
    $g.DrawImage($logo, (New-Object System.Drawing.Rectangle($x, $y, $logo.Width, $logo.Height)))
}

function Save-Canvas($bmp, $g, [string]$name) {
    $bmp.Save((Join-Path $here $name), [System.Drawing.Imaging.ImageFormat]::Bmp)
    $g.Dispose(); $bmp.Dispose()
}

# -- NSIS sidebar: 164x314 at 100%, welcome and finish pages -------------------
# The 100% layout scaled, floored to whole pixels: the logo centred across, its
# top at 72 of 314. sidebar.bmp is the 100% one (bundle.windows.nsis.sidebarImage).
foreach ($pct in 100, 125, 150, 175, 200) {
    $w = [int][Math]::Floor(164 * $pct / 100)
    $h = [int][Math]::Floor(314 * $pct / 100)
    $logo = Open-Logo ([int][Math]::Floor(88 * $pct / 100))
    $bmp, $g = New-Canvas $w $h $white
    Draw-Logo $g $logo ([int][Math]::Floor(($w - $logo.Width) / 2)) ([int][Math]::Floor(72 * $pct / 100))
    $logo.Dispose()
    Save-Canvas $bmp $g $(if ($pct -eq 100) { 'sidebar.bmp' } else { "sidebar-$pct.bmp" })
}

# -- NSIS header: 150x57, every other page -------------------------------------
# Drawn against the dialog's white header band at its right edge
# (MUI_HEADERIMAGE_RIGHT in hooks.nsh), so the logo sits flush right.
$bmp, $g = New-Canvas 150 57 $white
Draw-Logo $g $logo44 97 7
Save-Canvas $bmp $g 'header.bmp'

# -- WiX dialog: 493x312, welcome and finish -----------------------------------
# WiX writes its text over the right-hand side, on the same white.
$bmp, $g = New-Canvas 493 312 $white
Draw-Logo $g $logo88 38 72
Save-Canvas $bmp $g 'wix-dialog.bmp'

# -- WiX banner: 493x58, every other page --------------------------------------
# White with the logo at the far right; WiX draws the page title on the left.
$bmp, $g = New-Canvas 493 58 $white
Draw-Logo $g $logo44 440 7
Save-Canvas $bmp $g 'wix-banner.bmp'

$logo44.Dispose(); $logo88.Dispose()
Get-ChildItem (Join-Path $here '*.bmp') | ForEach-Object { "{0}  {1} bytes" -f $_.Name, $_.Length }
