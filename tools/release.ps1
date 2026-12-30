# release.ps1 - Builds every distributable variant and packages it for a release.
#
# Five packages come out of one codebase, selected by Cargo features:
#
#   RE0-QoL-Bundle          expanded + itembox + doors + saveanywhere
#   RE0-InventoryExpansion  expanded slots only
#   RE0-ItemBox             the item box only
#   RE0-DoorSkip            the door skip only
#   RE0-SaveAnywhere        saving without a typewriter only
#
# Save anywhere comes switched on wherever it is built in, the bundle
# included; SaveAnywhere=0 in the ini turns it off.
#
# Every package ships the DLL under the same name, re0inv.asi, on purpose:
# installing one variant over another replaces it, so two variants can never be
# loaded together fighting over the same hooks.
#
# Nothing from the game ships in any package, and no tool needs to be run: the
# mod itself writes the typewriter prompt's message archives on first launch,
# from the player's own files. Installing is copying the zip into the game
# folder.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\release.ps1
#
# Packages to try out, before there is a new version number, go elsewhere: what
# is in dist\ under a published number should be what was published.
#   powershell -ExecutionPolicy Bypass -File tools\release.ps1 -Out target\dev
#
# Then, to publish (asks nothing, uploads dist\*.zip to a tagged release):
#   gh release create v<version> dist\*.zip --title "..." --notes-file <notes>

param(
    [string]$Target = 'i686-pc-windows-gnu',
    [string]$Toolchain = '+stable-i686-pc-windows-gnu',

    # Only dist is emptied first. Anywhere else, files are written over.
    [ValidatePattern('^(dist|target\\\w[\w-]*)$')]
    [string]$Out = 'dist'
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot

# Ultimate ASI Loader (MIT, ThirteenAG) ships inside every package, so a
# player copies one zip and is done. Fetched and verified by tools\asi-loader.ps1.
. (Join-Path $PSScriptRoot 'asi-loader.ps1')

$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'cargo not found. Install Rust from https://rustup.rs'
}

Set-Location $repo

$version = (Select-String -Path 'crates\re0inv\Cargo.toml' -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value

$dist = Join-Path $repo $Out
if ($Out -eq 'dist' -and (Test-Path $dist)) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory -Path $dist -Force | Out-Null

$variants = @(
    @{
        Name = 'RE0-QoL-Bundle'
        Features = 'expanded,itembox,doors,saveanywhere'
        Ini = @{ Slots = 12; ItemBox = 1; SkipDoors = 1; SaveAnywhere = 1 }
        Blurb = 'Everything: 12 inventory slots per character, an item box at every typewriter, instant doors, and saving anywhere.'
        BlurbPt = 'Tudo: 12 slots de inventario por personagem, bau de itens em toda maquina de escrever, portas instantaneas, e salvar em qualquer lugar.'
        Messages = $true
    },
    @{
        Name = 'RE0-InventoryExpansion'
        Features = 'expanded'
        Ini = @{ Slots = 12; ItemBox = 0; SkipDoors = 0; SaveAnywhere = 0 }
        Blurb = '12 inventory slots per character instead of 6. Press down past the last row (or click the right stick) to scroll.'
        BlurbPt = '12 slots de inventario por personagem em vez de 6. Pressione para baixo alem da ultima fileira (ou clique o analogico direito) para rolar.'
        Messages = $false
    },
    @{
        Name = 'RE0-ItemBox'
        Features = 'itembox'
        Ini = @{ Slots = 6; ItemBox = 1; SkipDoors = 0; SaveAnywhere = 0 }
        Blurb = 'An item box, offered on every typewriter prompt, like the rest of the series.'
        BlurbPt = 'Um bau de itens, oferecido na propria mensagem da maquina de escrever, como no resto da serie.'
        Messages = $true
    },
    @{
        Name = 'RE0-DoorSkip'
        Features = 'doors'
        Ini = @{ Slots = 6; ItemBox = 0; SkipDoors = 1; SaveAnywhere = 0 }
        Blurb = 'Door transitions cut from about three and a half seconds to well under one.'
        BlurbPt = 'Transicoes de porta cortadas de uns tres segundos e meio para bem menos de um.'
        Messages = $false
    },
    @{
        Name = 'RE0-SaveAnywhere'
        Features = 'saveanywhere'
        Ini = @{ Slots = 6; ItemBox = 0; SkipDoors = 0; SaveAnywhere = 1 }
        Blurb = 'Save anywhere: press F5, or click both sticks together, and the save screen opens. No typewriter and no ink ribbon needed.'
        BlurbPt = 'Salvar em qualquer lugar: aperte F5, ou clique os dois analogicos juntos, e a tela de save abre. Nao precisa de maquina de escrever nem de fita.'
        Messages = $false
    }
)

# Panic messages and debug info name every source file by its full path, and
# with it the account of whoever built the package. These go on top of the
# flags in .cargo\config.toml; RUSTFLAGS would replace those.
$plainPaths = "target.$Target.rustflags=['--remap-path-prefix=$($env:USERPROFILE)=~', '--remap-path-prefix=$repo=.']"

$iniTemplate = Get-Content (Join-Path $repo 're0inv.ini') -Raw
$loader = Get-AsiLoader

foreach ($variant in $variants) {
    $name = $variant.Name
    Write-Host "Building $name ($($variant.Features))..." -ForegroundColor Cyan

    & cargo $Toolchain build -q --release --target $Target -p re0inv `
        --no-default-features --features $variant.Features --config $plainPaths
    if ($LASTEXITCODE -ne 0) { throw "$name build failed (exit $LASTEXITCODE)" }

    $stage = Join-Path $dist $name
    New-Item -ItemType Directory -Path (Join-Path $stage 'scripts') -Force | Out-Null

    Copy-Item (Join-Path $repo "target\$Target\release\re0inv.dll") `
        (Join-Path $stage 'scripts\re0inv.asi')

    # The loader, so the zip is the whole install.
    Copy-Item $loader.Dll (Join-Path $stage 'dinput8.dll')
    Copy-Item $loader.License (Join-Path $stage 'LICENSE-Ultimate-ASI-Loader.txt')

    # The ini preset: the template with this variant's switches applied.
    $ini = $iniTemplate
    $ini = $ini -replace '(?m)^Slots=\d+', "Slots=$($variant.Ini.Slots)"
    $ini = $ini -replace '(?m)^ItemBox=\d', "ItemBox=$($variant.Ini.ItemBox)"
    $ini = $ini -replace '(?m)^SkipDoors=\d', "SkipDoors=$($variant.Ini.SkipDoors)"
    $ini = $ini -replace '(?m)^SaveAnywhere=\d', "SaveAnywhere=$($variant.Ini.SaveAnywhere)"
    Set-Content (Join-Path $stage 're0inv.ini') -Value $ini -Encoding utf8

    $readme = @"
$name v$version
$('=' * ($name.Length + $version.Length + 2))

$($variant.Blurb)

For Resident Evil 0 HD Remaster on Steam (build Jan 28 2025).

INSTALL
Copy everything in this zip into the game folder (the one containing
re0hd.exe, usually ...\steamapps\common\Resident Evil 0). That is all.

The zip includes dinput8.dll, the Ultimate ASI Loader by ThirteenAG (MIT),
which is what loads scripts\re0inv.asi. If another mod already put a
dinput8.dll there, keep either one: it is the same loader.
$(if ($variant.Messages) { "
On the first launch the mod writes the typewriter prompt's text files
(msg_*_inv.arc) from your own game files. Your original files are never
modified, so verifying the game files on Steam reports nothing." })

HOW TO USE
$(if ($variant.Features -match 'expanded|itembox') { "- Inventory: with the cursor on the bottom row, press down again to scroll.
  The right stick click and Page Up / Page Down also scroll.
" })$(if ($variant.Features -match 'itembox') { "- Item box: use a typewriter and pick the new choice on its prompt. With
  the cursor on an item (or on an empty slot, to take something out), press
  left to walk into the box and confirm on a slot there to swap the two.
  Right on the box's right edge, or cancel, walks back. Exchange does the
  same and still works. Home or a left stick click also opens the box near
  a typewriter.
" })$(if ($variant.Features -match 'expanded|itembox') { "- Combine: the first item's row stays on screen while the rest scrolls, so
  the second item can be on any page.
- Lost items: if something the story needs goes missing (the hookshot, a key,
  a gun there is only one of), it comes back after some seconds of walking
  around. What you left on a floor stays there. RecoverItems=0 turns it off.
" })$(if ($variant.Features -match 'saveanywhere') { "- Save anywhere: press F5, or click both sticks together, and the save
  screen opens. No ink ribbon needed, and none is used up; typewriters still
  use one. If you want it to use one too, set SaveNeedsRibbon=1 in re0inv.ini.
  SaveAnywhere=0 turns it off.
" })$(if ($variant.Features -match 'doors') { "- Doors: nothing to press. SkipDoors=0 in re0inv.ini brings the animation
  back.
" })$(if ($variant.Features -ne 'doors') { "- Backups: the mod keeps copies of your save in the re0inv_backups folder.
  If an item disappears, close the game and copy the two files from the
  folder of your choice back: data0.bin to Steam's userdata folder for this
  game, re0inv_saves.bin to the game folder.
" })
If the game freezes, wait about fifteen seconds before closing it: the mod
writes re0inv_hang.dmp and re0inv_hang.txt next to the game. Send those with
re0inv.log when reporting a problem.

Only one variant of this mod can be installed at a time; installing another
one over it replaces it.

UNINSTALL
Delete scripts\re0inv.asi, re0inv.ini, re0inv.log and re0inv_hang.* from the
game folder. dinput8.dll can go too, unless another mod uses it.
re0inv_saves.bin holds the mod's own saved items (extra slots and box) - keep
it if you plan to reinstall, delete it otherwise.
$(if ($variant.Messages) { "Also delete nativePC\arc\message\msg_*_inv.arc." })

Settings live in re0inv.ini. Set Mod=0 to disable without uninstalling.

-------------------------------------------------------------------------------

$($variant.BlurbPt)

Para Resident Evil 0 HD Remaster na Steam (build de 28 de janeiro de 2025).

INSTALAR
Copie tudo deste zip para a pasta do jogo (a que contem o re0hd.exe,
normalmente ...\steamapps\common\Resident Evil 0). So isso.

O zip inclui o dinput8.dll, o Ultimate ASI Loader do ThirteenAG (MIT), que e
quem carrega o scripts\re0inv.asi. Se outro mod ja colocou um dinput8.dll
la, tanto faz qual fica: e o mesmo carregador.
$(if ($variant.Messages) { "
Na primeira vez que o jogo abrir, o mod gera os textos da maquina de
escrever (msg_*_inv.arc) a partir dos seus proprios arquivos. Os originais
nunca sao modificados; verificar os arquivos na Steam nao acusa nada." })

COMO USAR
$(if ($variant.Features -match 'expanded|itembox') { "- Inventario: com o cursor na ultima fileira, aperte para baixo de novo para
  rolar. Clique do analogico direito e Page Up / Page Down tambem rolam.
" })$(if ($variant.Features -match 'itembox') { "- Bau de itens: use uma maquina de escrever e escolha a opcao nova na
  mensagem dela. Com o cursor num item (ou num slot vazio, para tirar algo
  do bau), aperte para a esquerda para entrar no bau e confirme num slot de
  la para trocar os dois. Direita na borda direita do bau, ou cancelar,
  volta. O Exchange faz o mesmo e continua funcionando. Home ou clique do
  analogico esquerdo tambem abre o bau perto de uma maquina.
" })$(if ($variant.Features -match 'expanded|itembox') { "- Combine: a fileira do primeiro item fica na tela enquanto o resto rola,
  entao o segundo item pode estar em qualquer pagina.
- Item perdido: se sumir algo que a historia precisa (o hookshot, uma chave,
  uma arma que so existe uma), ele volta depois de alguns segundos andando. O
  que voce deixou no chao continua la. RecoverItems=0 desliga.
" })$(if ($variant.Features -match 'saveanywhere') { "- Salvar em qualquer lugar: aperte F5, ou clique os dois analogicos juntos,
  e a tela de save abre. Nao precisa de fita e nao gasta nenhuma; a maquina
  de escrever continua gastando. Se quiser que gaste, ponha SaveNeedsRibbon=1
  no re0inv.ini. SaveAnywhere=0 desliga.
" })$(if ($variant.Features -match 'doors') { "- Portas: nada para apertar. SkipDoors=0 no re0inv.ini traz a animacao de
  volta.
" })$(if ($variant.Features -ne 'doors') { "- Backups: o mod guarda copias do seu save na pasta re0inv_backups. Se um
  item sumir, feche o jogo e copie de volta os dois arquivos da pasta que
  escolher: data0.bin para a pasta userdata da Steam deste jogo,
  re0inv_saves.bin para a pasta do jogo.
" })
Se o jogo travar, espere uns quinze segundos antes de fechar: o mod grava
re0inv_hang.dmp e re0inv_hang.txt ao lado do jogo. Mande esses junto com o
re0inv.log ao relatar um problema.

So uma variante deste mod pode estar instalada por vez; instalar outra por
cima substitui.

DESINSTALAR
Apague scripts\re0inv.asi, re0inv.ini, re0inv.log e re0inv_hang.* da pasta
do jogo. O dinput8.dll tambem pode ir, a menos que outro mod use ele.
re0inv_saves.bin guarda os itens salvos pelo mod (slots extras e bau) -
mantenha se pretende reinstalar, apague caso contrario.
$(if ($variant.Messages) { "Apague tambem nativePC\arc\message\msg_*_inv.arc." })

Configuracoes em re0inv.ini. Mod=0 desativa sem desinstalar.
"@
    Set-Content (Join-Path $stage 'README.txt') -Value $readme -Encoding utf8

    $zip = Join-Path $dist "$name-v$version.zip"
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -Force
    Write-Host ("Packaged {0} ({1:N0} bytes)" -f $zip, (Get-Item $zip).Length) -ForegroundColor Green
}

# The loop leaves the last variant's DLL in target\, and install.ps1 copies
# whatever is there: a dev install right after a release shipped the door skip
# alone. Rebuild the full mod so target\ holds what a developer expects.
Write-Host 'Restoring the default build...' -ForegroundColor Cyan
& cargo $Toolchain build -q --release --target $Target -p re0inv
if ($LASTEXITCODE -ne 0) { throw "default build failed (exit $LASTEXITCODE)" }

Write-Host ''
Write-Host "Packages in $dist" -ForegroundColor Cyan
Write-Host "Publish with: gh release create v$version dist\*.zip --title `"v$version`" --notes-file docs\next-release.md" -ForegroundColor DarkGray
