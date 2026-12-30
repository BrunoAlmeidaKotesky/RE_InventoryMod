# RE0 QoL

*In English: [README.md](README.md)*

Quatro mods pequenos para **Resident Evil 0 HD Remaster** na Steam. Instale
todos ou só o que você quiser.

- **Inventário expandido**: 12 slots por personagem em vez de 6. O painel
  continua mostrando 6 de cada vez, você rola para ver o resto. A quantidade
  é você quem escolhe: `Slots=8` no `re0inv.ini`, qualquer número par de 6 a
  32 (ímpar é arredondado para cima).
- **Baú de itens**: toda máquina de escrever tem um baú, como nos outros
  jogos da série.
- **Portas instantâneas**: tira a animação de porta entre as salas.
- **Salvar em qualquer lugar**: uma tecla abre a tela de save onde você
  estiver, sem precisar de máquina de escrever nem de fita.

O mod também guarda backups do seu save sozinho, para dar para recuperar um
item perdido. E se sumir algo que a história precisa, ele percebe e devolve.

Nada na pasta do jogo é substituído. Os slots extras e o baú ficam salvos
num arquivo separado ao lado do jogo (`re0inv_saves.bin`) e os saves do jogo
não são tocados. No pior caso, se o mod quebrar, você perde o que estava
nos slots extras ou no baú, não o seu progresso.

Isto é um beta. Só testei na minha máquina. Faça backup dos saves antes de
experimentar, eles ficam em `...\Steam\userdata\<seu id>\339340\remote`.

## Requisitos

- Resident Evil 0 HD Remaster na Steam, build atual (28 de janeiro de
  2025). Em qualquer outra build o mod carrega, escreve uma linha no
  `re0inv.log` avisando, e não muda nada.
- Mais nada. O Ultimate ASI Loader (`dinput8.dll`) já vem no zip.

## Instalar

Baixe um zip da
[release mais recente](https://github.com/BrunoAlmeidaKotesky/RE_InventoryMod/releases/latest):

| Zip | O que tem dentro |
|---|---|
| `RE0-QoL-Bundle` | Os quatro. Cada um pode ser desligado no `re0inv.ini`. |
| `RE0-InventoryExpansion` | Só os 12 slots |
| `RE0-ItemBox` | Só o baú |
| `RE0-DoorSkip` | Só as portas instantâneas |
| `RE0-SaveAnywhere` | Só o salvar em qualquer lugar |

Extraia na pasta do jogo, a que tem o `re0hd.exe` (normalmente
`C:\Program Files (x86)\Steam\steamapps\common\Resident Evil 0`). Só isso.

Se já existir um `dinput8.dll` de outro mod, fique com qualquer um, é o
mesmo carregador. O "verificar integridade dos arquivos" da Steam não vai
reclamar, nenhum arquivo original é mexido.

## Como funciona no jogo

**Rolar o inventário.** Com o cursor na última fileira, aperte para baixo
mais uma vez e o painel rola. Clicar o analógico direito, ou Page Up / Page
Down no teclado, também rola. No fim ele volta pro começo. Um contador
pequeno ao lado do painel, tipo `7-12 / 12`, diz quais slots estão na tela.

**Baú de itens.** Use uma máquina de escrever e aparece uma opção nova na
mensagem dela. O baú abre à esquerda, onde normalmente fica o inventário do
parceiro, com o título ITEM BOX e um contador próprio. Para mover algo, deixe
o cursor no item (ou num slot vazio, para tirar algo do baú) e aperte para a
esquerda: o cursor entra no baú, e confirmar num slot de lá troca os dois.
Aperte para a direita na borda direita do baú, ou cancele, para voltar. O
comando Exchange faz a mesma coisa e continua funcionando. Se estiver do lado
de uma máquina com o inventário aberto, Home (ou clicar o analógico esquerdo)
também abre o baú. Ele fecha junto com o inventário.

**Combinar.** A fileira do primeiro item que você escolheu fica na tela
enquanto o resto rola, então o segundo item pode estar em qualquer página.

**Salvar em qualquer lugar.** Aperte F5, ou clique os dois analógicos do
controle ao mesmo tempo, e a tela de save do próprio jogo abre. Só responde
enquanto você está andando com o controle do personagem: não durante porta,
mensagem, cena ou inventário, nem com contagem regressiva correndo. Não
precisa de fita e não gasta nenhuma, tenha você quantas tiver; a máquina de
escrever continua gastando. Se preferir que gaste, ponha `SaveNeedsRibbon=1` no
`re0inv.ini`: aí você precisa de uma fita para salvar assim, e ela é gasta.
`SaveAnywhere=0` desliga, e `SaveKey` troca a tecla. O jogo só tem nome para
sala com máquina de escrever, então a entrada na lista de saves leva o nome da
sala de save em que você está, ou da última por onde passou.

**Item da história perdido.** O hookshot, as chaves, as placas, as armas que
só existem uma: se você já pegou, ainda precisa e ele não está em lugar nenhum
(ninguém carrega, não está no baú nem no chão), ele volta depois de alguns
segundos andando. Vai para quem você está jogando, ou para o baú se não
houver espaço, ou para o parceiro. O que você deixou em algum lugar continua
lá, e o que a história já usou não volta. `RecoverItems=0` desliga. Vem no
bundle e nos pacotes de inventário e de baú.

**Configurações** ficam no `re0inv.ini`. Cada opção tem um comentário do
lado. `Mod=0` desliga tudo sem desinstalar.

## Deu problema?

Olhe primeiro o `re0inv.log` na pasta do jogo.

**O mod não faz nada e não existe `re0inv.log`** (ou ele está com data antiga):
o Windows bloqueou o mod antes de ele iniciar. No Windows 11 costuma ser o
Smart App Control, que recusa arquivo sem assinatura digital e não avisa. Ele
não tem exceção por arquivo; o mod só carrega com ele desligado (Segurança do
Windows > Controle de aplicativos e do navegador > Smart App Control). Essa
decisão é sua, o mod não tem como contornar.

**Itens somem:** primeiro atualize para a 1.5.1 ou mais nova. As versões
antigas podiam perder itens ao carregar um save ou ao largar um no chão. Um
save que já perdeu algo que a história precisa recebe de volta. Se continuar
acontecendo, confira se `scripts\re0box.asi` não está na pasta do jogo; os
dois mods não funcionam juntos.

Se o jogo travar, não feche na hora. Dê uns 15 segundos: o mod percebe o
travamento e grava `re0inv_hang.dmp` e `re0inv_hang.txt` ao lado do jogo.
Sem eles não tenho como saber onde travou. Abra uma
[issue](https://github.com/BrunoAlmeidaKotesky/RE_InventoryMod/issues) e
anexe os dois junto com o log.

## Recuperando um item

O mod guarda cópias do seu save em `re0inv_backups`, dentro da pasta do jogo:
uma de quando o jogo foi aberto e uma depois de cada save, as dez últimas por
padrão. Cada uma é uma pasta com data e hora no nome e dois arquivos dentro.

O que a história precisa volta sozinho. Para qualquer outra coisa que sumir:

1. Feche o jogo.
2. Escolha a pasta de antes de ele sumir.
3. Copie o `data0.bin` dela por cima do que está em
   `...\Steam\userdata\<seu id>\339340\remote`.
4. Copie o `re0inv_saves.bin` dela por cima do que está na pasta do jogo.
5. Abra o jogo. Se o Steam perguntar qual save manter, escolha o local.

`Backups=0` no `re0inv.ini` desliga, e `BackupsKept` muda quantas ficam.

## Desinstalar

Antes de tirar o mod, mova o que você quer guardar para os seis primeiros
slots. Os slots extras e o baú não fazem parte do save do jogo, então o jogo
não vai enxergar eles depois que o mod sair.

Depois apague da pasta do jogo:

- `scripts\re0inv.asi`
- `re0inv.ini`, `re0inv.log`, `re0inv_hang.dmp`, `re0inv_hang.txt`
- `nativePC\arc\message\msg_*_inv.arc` (o texto da máquina de escrever que
  o mod gerou)
- `dinput8.dll`, a menos que outro mod use ele

O `re0inv_saves.bin` guarda os itens do mod. Mantenha se pretende
reinstalar.

## Limitações conhecidas

- Não funciona junto com o [re0box](https://github.com/descawed/re0box).
  Os dois mexem na mesma parte do jogo, escolha um.
- Só uma variante do zip por vez. Instalar uma segunda por cima substitui a
  primeira.

## Compilar do código

Rust, target GNU de 32 bits:

```
rustup target add i686-pc-windows-gnu
tools\build.ps1
```

O `tools\release.ps1` gera os zips. As anotações sobre o interior do
jogo (endereços, estruturas, o que a engenharia reversa achou) estão em
[docs/](docs/).

## Créditos

- [Ultimate ASI Loader](https://github.com/ThirteenAG/Ultimate-ASI-Loader)
  do ThirteenAG, vai sem modificação em cada zip sob a licença MIT dele
  (`LICENSE-Ultimate-ASI-Loader.txt`).
- [re0box](https://github.com/descawed/re0box) do descawed, o primeiro mod
  de baú para este jogo. Foi minha referência de como o jogo lida com o
  inventário. Nenhum código dele é usado aqui; ele não tem licença, então
  todos os direitos ficam com o autor.

As releases não contêm nenhum arquivo do jogo. O mod lê o que precisa da sua
própria instalação. Não mexe no DRM da Steam e precisa de uma cópia
legítima. Resident Evil é marca da Capcom e este projeto não tem ligação com
a Capcom.

Código sob a [licença MIT](LICENSE).
