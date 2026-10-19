# Generates the installer artwork - NSIS and WiX - around the app icon.
#
# Both installers take BMPs at fixed sizes and do not scale them:
#   NSIS  header strip 150x57, welcome/finish sidebar 164x314
#   WiX   banner 493x58, welcome/finish dialog 493x312
# They are committed next to this script so a build never depends on running
# it. The logos come from scripts/gen-win-icons.mjs, rendered at exactly the
# size they are placed at here, so nothing is resampled on the way in.
#
# Every piece sits on white, like the dialog around it, so the icon tile reads
# the same on every page - welcome, install, finish and uninstall - rather than
# dark on some and light on others.
#
#   npm run icons:win        (regenerates the logos, then runs this)

Add-Type -AssemblyName System.Drawing

$here = Split-Path -Parent $MyInvocation.MyCommand.Path

$white = [System.Drawing.Color]::White
# Name in the tile's own charcoal, tagline a step lighter.
$ink = [System.Drawing.Color]::FromArgb(0x2C, 0x2C, 0x2E)
$muted = [System.Drawing.Color]::FromArgb(0x6E, 0x6E, 0x73)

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
    # Logo, name and tagline: the NSIS sidebar is this panel alone, the WiX
    # dialog carries it down its left edge.
    Draw-Logo $g $logo88 38 72
    # Grayscale anti-aliasing. The default ClearType rendering bakes subpixel
    # colour into the bitmap - orange and blue fringes on every letter, tuned to
    # one screen's pixel layout and wrong on every other.
    $g.TextRenderingHint = 'AntiAliasGridFit'
    $fmt = New-Object System.Drawing.StringFormat
    $fmt.Alignment = 'Center'
    $name = New-Object System.Drawing.SolidBrush($ink)
    $font = New-Object System.Drawing.Font('Segoe UI Semibold', 15, [System.Drawing.FontStyle]::Regular)
    $g.DrawString('OpenPrompt', $font, $name, (New-Object System.Drawing.RectangleF(0, 196, 164, 30)), $fmt)
    $small = New-Object System.Drawing.Font('Segoe UI', 8)
    $tag = New-Object System.Drawing.SolidBrush($muted)
    $g.DrawString('Capture prompts from', $small, $tag, (New-Object System.Drawing.RectangleF(0, 226, 164, 18)), $fmt)
    $g.DrawString('your AI IDEs', $small, $tag, (New-Object System.Drawing.RectangleF(0, 240, 164, 18)), $fmt)
    $font.Dispose(); $small.Dispose(); $name.Dispose(); $tag.Dispose(); $fmt.Dispose()
}

function Save-Canvas($bmp, $g, [string]$name) {
    $bmp.Save((Join-Path $here $name), [System.Drawing.Imaging.ImageFormat]::Bmp)
    $g.Dispose(); $bmp.Dispose()
}

# -- NSIS sidebar: 164x314, welcome and finish pages ---------------------------
$bmp, $g = New-Canvas 164 314 $white
Draw-Panel $g
Save-Canvas $bmp $g 'sidebar.bmp'

# -- NSIS header: 150x57, every other page -------------------------------------
# Drawn against the dialog's white header band at its right edge
# (MUI_HEADERIMAGE_RIGHT in hooks.nsh), so the logo sits flush right.
$bmp, $g = New-Canvas 150 57 $white
Draw-Logo $g $logo44 97 7
Save-Canvas $bmp $g 'header.bmp'

# -- WiX dialog: 493x312, welcome and finish -----------------------------------
# WiX writes its text over the right-hand side, on the same white.
$bmp, $g = New-Canvas 493 312 $white
Draw-Panel $g
Save-Canvas $bmp $g 'wix-dialog.bmp'

# -- WiX banner: 493x58, every other page --------------------------------------
# White with the logo at the far right; WiX draws the page title on the left.
$bmp, $g = New-Canvas 493 58 $white
Draw-Logo $g $logo44 440 7
Save-Canvas $bmp $g 'wix-banner.bmp'

$logo44.Dispose(); $logo88.Dispose()
Get-ChildItem (Join-Path $here '*.bmp') | ForEach-Object { "{0}  {1} bytes" -f $_.Name, $_.Length }
