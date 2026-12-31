# Jogar no Canary 15.25 pelo navegador ou pelo Windows

Este guia usa o [Canary local no WSL](../../wsl/README.md). O jogo e o login
continuam no servidor. O OTClient roda no computador do jogador. Se estiver
instalando do zero, veja a [preparação](#preparar-o-navegador-uma-vez).

## Abrir no dia a dia

Com a [inicialização automática](autostart/README.md), basta abrir
[http://127.0.0.1:18725/](http://127.0.0.1:18725/) depois de entrar no Windows.
O serviço funciona em segundo plano. Use **Abrir Canary.cmd** apenas no modo manual.

| Quero | Como entrar |
| --- | --- |
| Jogar no navegador | Abra [o cliente local](http://127.0.0.1:18725/). Escolha **Play**, informe e-mail e senha, clique em **Log in** e selecione o personagem. Se solicitado, preencha **Authentication code**. |
| Assistir no navegador | Na mesma página, escolha **Watch** e selecione uma transmissão. O cliente usa `@cast` com senha vazia. |
| Jogar pelo Windows | Abra `otclient.exe` na instalação do [cliente desktop](../../client/README.md). Selecione **1525**, ative **HTTP login** e use `http://127.0.0.1:8080/login.php` com sua conta. Para assistir, use `@cast` com senha vazia. O desktop funciona com o servidor do navegador fechado. |

Para trocar de cliente, faça **logout** e aguarde o personagem sair do mundo
antes de entrar pelo outro. A conta e o progresso são os mesmos. Cada cliente
tem suas próprias preferências. Para encerrar o serviço manual, saia do jogo,
feche a aba e pressione **Ctrl+C** no terminal do cliente. O Canary continua ativo.

A interface web abre em inglês, sem áudio e com limite inicial de **30 FPS**.
Se estiver fluido, experimente **60 FPS**. O navegador também usa CPU, GPU e
memória. Feche o outro cliente antes de comparar o desempenho.

### Se o servidor estiver desligado

No Ubuntu, use a pasta da implantação existente. Confira os serviços antes de
iniciar os que estiverem parados. Para instalar o servidor pela primeira vez,
siga o [guia WSL](../../wsl/README.md#operação).

```bash
cd ~/canary-bots-wsl/deployment/wsl
docker compose ps -a
# Se necessário, inicie os serviços já criados
docker compose start database game web
docker compose ps
python3 smoke.py
```

Aguarde a saúde do jogo e o carregamento dos bots antes de usar **Watch**.
O endereço `8088/login` pertence ao quickstart Docker. O [perfil antigo
1500](../README.md) tem outro empacotador e outra instalação.

## Como manter as janelas no lugar

- Volte pelo mesmo perfil do navegador e pelo endereço exato
  `http://127.0.0.1:18725/`. Use uma aba de jogo por vez. Outro perfil,
  outra porta e janelas privativas têm armazenamento separado.
- Ajuste painéis, divisórias, atalhos e barras. Aguarde uns três segundos após
  a última mudança e faça logout normalmente. As preferências são gravadas
  ao soltar o mouse, periodicamente enquanto estiver online e ao sair do jogo.
- O navegador guarda um conjunto de preferências por modo, compartilhado
  pelas contas que usam o mesmo perfil. As chaves de `localStorage` são
  `canary.1525.v1.play`, `canary.1525.v1.watch` e `canary.1525.v1.fps`.
  O limite de FPS vale para os dois modos. O layout fica neste navegador.
- A aplicação mantém a sessão em memória. O filtro salva apenas os arquivos
  e opções de interface previstos, incluindo o conteúdo dos atalhos. Evite
  segredos nos atalhos. O gerenciador de senhas do navegador é independente.
- Se aparecer **Settings could not be saved**, confira o espaço e as permissões
  do site, feche abas duplicadas e reabra o cliente. Uma aba desatualizada
  bloqueia a gravação para proteger mudanças da outra. Limpar os dados do site
  apaga as preferências. Para redefinir só um modo, feche o jogo e apague
  apenas a chave correspondente no armazenamento local do site.

## Preparar o navegador uma vez

Use o checkout do Canary no Windows, visível no WSL. Os comandos assumem
os repositórios lado a lado no disco E. Ajuste o caminho se necessário.
O empacotador usa Python 3.11+, Node.js e OpenSSL no Ubuntu. O modo manual
usa Python 3.11+ com `aiohttp` no Windows. O automático usa Docker Desktop. Use Chrome ou Edge com WebGL.

1. Obtenha os [assets 15.25](../../client/README.md) de uma fonte autorizada.
   Confira `data/things/1525/catalog-content.json` e os arquivos do catálogo.
   Separe um build web limpo do [OTClient a392c99](https://github.com/dandpb/tibia-otclient/tree/a392c99f36cd3cca03af0a215493d7e3793bcc39).
   No Ubuntu, escolha **uma** das opções abaixo.

   **Compilar a partir do código**, inclusive depois que o artefato expirar.
   Use uma pasta nova e Docker com BuildKit. O diretório exportado contém
   `otclient.html`, `otclient.js`, `otclient.wasm` e `otclient.data`.

   ```bash
   work=$(mktemp -d)
   git clone https://github.com/dandpb/tibia-otclient.git "$work/src"
   git -C "$work/src" checkout --detach a392c99f36cd3cca03af0a215493d7e3793bcc39
   docker build --output "type=local,dest=$work/out" -f "$work/src/Dockerfile.browser" "$work/src"
   build="$work/out/otclient-web"
   ```

   **Ou usar o ZIP verificado** da [execução do CI](https://github.com/dandpb/tibia-otclient/actions/runs/50680650361)
   enquanto disponível, com GitHub CLI autenticado. O empacotador confere o
   SHA-256 do ZIP. Para um diretório, use apenas um build próprio de confiança.

   ```bash
   build="$(mktemp -d)/ci.zip"
   gh api repos/dandpb/tibia-otclient/actions/artifacts/17389027265/zip > "$build"
   ```

2. Na mesma sessão Ubuntu, monte o cliente com a chave **pública** da implantação.
   Confira a impressão digital SHA-256 do DER com a instalação de confiança.
   Use apenas o PEM público exportado. Após uma rotação, repita esta etapa
   com a nova impressão digital e atualize também o [desktop](../../client/README.md#rsa-public-key).
   Feche o servidor web local antes de substituir o pacote.

   ```bash
   cd /mnt/e/Development/tibia/canary-bots-with-cast/deployment/browser/otclient-1525
   pub=~/canary-bots-wsl/deployment/wsl/runtime/config/canary-rsa-public.pem
   openssl pkey -pubin -in "$pub" -outform DER | sha256sum
   read -rp 'SHA-256 verificado, em hexadecimal: ' fingerprint
   python3 preparar.py --build "$build" --assets ../../../../tibia-otclient/data/things/1525 \
     --public-key "$pub" --fingerprint "$fingerprint"
   ```

3. **Modo automático** — Siga o [guia de inicialização automática](autostart/README.md#instalação-inicial)
   a partir da etapa 2. Ele usa o pacote gerado acima.

   **Modo manual** — No PowerShell, instale a dependência e abra o cliente.
   Mantenha o terminal aberto enquanto joga.

   ```powershell
   Set-Location E:\Development\tibia\canary-bots-with-cast\deployment\browser\otclient-1525
   python -m venv .venv
   .\.venv\Scripts\python.exe -m pip install -r requirements.txt
   & '.\Abrir Canary.cmd'
   ```

   Nas próximas vezes, basta o atalho. Também é possível executar
   `.\.venv\Scripts\python.exe servidor.py --abrir`. Se a porta estiver
   ocupada pelo cliente já aberto, volte à página existente.

## Estrutura e diagnóstico

| Parte | Papel |
| --- | --- |
| `preparar.py` e [pin_client.py](../../client/pin_client.py) | Validam a estrutura do build, o catálogo e a chave pública. Adaptam o login, o protocolo, o áudio e o WebSocket no pacote local. O checkout do desktop permanece intacto. |
| `inicio.html`, `preferencias.lua` e `preferencias.js` | Tela inicial, entrega da sessão em memória, gravação e restauração seletivas. |
| `perfil.py` e `servidor.py` | Servem os quatro arquivos de `runtime/local` só em `127.0.0.1:18725`, com isolamento de origem para as threads do WebAssembly. `POST /login.php` segue para `8080/login.php`. O WebSocket binário `/world` segue para TCP `7172`. |
| `runtime/` | Saída local recriável. O Git exclui o pacote gerado, os arquivos do jogo, os PEM e o ambiente Python desta pasta. |

Não exponha o serviço na rede. A página depende do servidor local e dos
cabeçalhos de isolamento. Abrir o HTML por `file://` ou colocá-lo em um
servidor estático comum impede o funcionamento completo. Se a página abrir
mas o login falhar, confira o serviço web e o mundo anunciado em
`127.0.0.1:7172`. Se o mapa não abrir, confira o logout anterior, o
protocolo e a chave pública. Após sair de uma transmissão, aguarde um minuto
antes de reconectar. Para voltar ao desktop, encerre o cliente web e abra
o executável habitual.

### Verificar mudanças

Na pasta desta aplicação, com a dependência Python instalada, execute
`python -m unittest -v test_browser` e `node test_preferences.cjs`. Os
testes usam serviços simulados e armazenamento em memória. Para conferir
a tela com o servidor aberto, use um Chromium de teste com Playwright.

```powershell
npm install --no-save --package-lock=false playwright-core@1.65.0
npx playwright-core install chromium
node smoke.cjs
```

O teste abre um perfil temporário, confere inglês e FPS, simula a solicitação
de segundo fator e inicia **Watch** até o pedido da lista. Confira visualmente
a lista no uso normal. Para testar o mapa e o layout com uma conta descartável,
use um piloto isolado. Passe `--piloto` a `preparar.py`, `servidor.py` e
`smoke.cjs`, com o PEM e a impressão digital do piloto. O perfil usa
`runtime/piloto`, portas `18726 → 18080/17172` e restringe **Play** a
`pilot@example.invalid`. Entre, ande, mova um painel, saia e reabra no
mesmo perfil para conferir a posição. Não use credenciais pessoais no piloto.
