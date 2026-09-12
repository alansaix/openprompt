# Generates the installer artwork - NSIS and WiX - around the app icon.
#
# Both installers take BMPs at fixed sizes and do not scale them:
#   NSIS  header strip 150x57, welcome/finish sidebar 164x314
#   WiX   banner 493x58, welcome/finish dialog 493x312
# They are committed next to this script so a build never depends on running
# it. The logos come from scripts/gen-win-icons.mjs, rendered at exactly the
# size they are placed at here, so nothing is resampled on the way in.
#
#   npm run icons:win        (regenerates the logos, then runs this)

Add-Type -AssemblyName System.Drawing

$here = Split-Path -Parent $MyInvocation.MyCommand.Path

# The panel is the icon tile's own matte charcoal.
$charcoal = [System.Drawing.Color]::FromArgb(0x2C, 0x2C, 0x2E)
$white = [System.Drawing.Color]::White

function Open-Logo([int]$size) {
    $path = Join-Path $here "logo-$size.png"
    if (-not (Test-Path $path)) { throw "missing $path - run: node scripts/gen-win-icons.mjs" }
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
    # only soften it. Restored afterwards: these modes also shape the text.
    $g.InterpolationMode = 'NearestNeighbor'
    $g.PixelOffsetMode = 'Half'
    $g.DrawImage($logo, (New-Object System.Drawing.Rectangle($x, $y, $logo.Width, $logo.Height)))
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
}

function Draw-Panel($g) {
    # Logo, name and tagline on the charcoal panel: the NSIS sidebar is this
    # panel alone, the WiX dialog carries it down its left edge.
    Draw-Logo $g $logo88 38 72
    $fmt = New-Object System.Drawing.StringFormat
    $fmt.Alignment = 'Center'
    $ink = New-Object System.Drawing.SolidBrush($white)
    $font = New-Object System.Drawing.Font('Segoe UI Semibold', 15, [System.Drawing.FontStyle]::Regular)
    $g.DrawString('OpenPrompt', $font, $ink, (New-Object System.Drawing.RectangleF(0, 196, 164, 30)), $fmt)
    $small = New-Object System.Drawing.Font('Segoe UI', 8)
    $faint = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(220, 255, 255, 255))
    $g.DrawString('Capture prompts from', $small, $faint, (New-Object System.Drawing.RectangleF(0, 226, 164, 18)), $fmt)
    $g.DrawString('your AI IDEs', $small, $faint, (New-Object System.Drawing.RectangleF(0, 240, 164, 18)), $fmt)
    $font.Dispose(); $small.Dispose(); $ink.Dispose(); $faint.Dispose(); $fmt.Dispose()
}

function Save-Canvas($bmp, $g, [string]$name) {
    $bmp.Save((Join-Path $here $name), [System.Drawing.Imaging.ImageFormat]::Bmp)
    $g.Dispose(); $bmp.Dispose()
}

# -- NSIS sidebar: 164x314, welcome and finish pages ---------------------------
$bmp, $g = New-Canvas 164 314 $charcoal
Draw-Panel $g
Save-Canvas $bmp $g 'sidebar.bmp'

# -- NSIS header: 150x57, every other page -------------------------------------
# White, because NSIS draws it against the dialog's own white header band.
$bmp, $g = New-Canvas 150 57 $white
Draw-Logo $g $logo44 97 7
Save-Canvas $bmp $g 'header.bmp'

# -- WiX dialog: 493x312, welcome and finish -----------------------------------
# WiX writes its text over the right-hand side, so only the left 164px is panel.
$bmp, $g = New-Canvas 493 312 $white
$panel = New-Object System.Drawing.SolidBrush($charcoal)
$g.FillRectangle($panel, 0, 0, 164, 312)
$panel.Dispose()
Draw-Panel $g
Save-Canvas $bmp $g 'wix-dialog.bmp'

# -- WiX banner: 493x58, every other page --------------------------------------
# White with the logo at the far right; WiX draws the page title on the left.
$bmp, $g = New-Canvas 493 58 $white
Draw-Logo $g $logo44 440 7
Save-Canvas $bmp $g 'wix-banner.bmp'

$logo44.Dispose(); $logo88.Dispose()
Get-ChildItem (Join-Path $here '*.bmp') | ForEach-Object { "{0}  {1} bytes" -f $_.Name, $_.Length }
