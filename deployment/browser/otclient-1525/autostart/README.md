# Inicialização automática do OTClient Web 15.25

Depois de entrar no Windows, abra [http://127.0.0.1:18725/](http://127.0.0.1:18725/)
e escolha **Play** ou **Watch**. Você pode salvar esse endereço nos favoritos.
O serviço roda em segundo plano. A aba só abre quando você quiser.
Use o mesmo perfil do navegador para manter o layout e os atalhos.

Se já houver uma sessão no servidor manual, continue jogando. A tarefa aguarda
a liberação da porta. Fechar só a aba mantém o servidor manual ativo.
Depois do logout do personagem, encerre aquele terminal com **Ctrl+C** ou
deixe a transição para o próximo login do Windows.

## Instalação inicial

Use o [Canary no WSL](../../../wsl/README.md#operação) com Docker Desktop,
integração com o Ubuntu e os serviços `game` e `web` na rede
`canary-bots-wsl_default`. A tarefa original do Canary inicia o Docker Desktop.
Em outra máquina, confira se o Docker Desktop inicia ao entrar no Windows.

1. Complete as etapas 1 e 2 da [preparação do cliente](../README.md#preparar-o-navegador-uma-vez)
   no checkout do Windows. Use o perfil local para gerar `runtime/local`.
   Ajuste a letra do disco e a pasta do repositório nos exemplos.
2. No Ubuntu, prepare uma **nova** pasta de implantação e crie apenas o
   container do cliente. A criação deixa a porta livre para a sessão atual.

   ```bash
   cd /mnt/e/Development/tibia/canary-bots-with-cast/deployment/browser/otclient-1525
   bash autostart/stage.sh
   cd ~/canary-bots-wsl/deployment/browser/otclient-1525
   sha256sum -c SHA256SUMS
   docker compose build otclient-web
   docker compose create --no-build --pull never otclient-web
   docker compose ps -a otclient-web
   ```

   O script espera que as alterações do cliente estejam commitadas. Ele recusa
   uma pasta já existente e separa os quatro arquivos gerados em `public/`.
   O Docker usa somente `image/` como contexto de build. O arquivo `REVISION`
   identifica a revisão do Canary e `SHA256SUMS` permite verificar a cópia.
3. No PowerShell, execute os scripts na cópia local do Windows. Use o mesmo
   usuário que inicia o Canary. O primeiro comando de instalação simula a
   operação e o segundo registra e inicia a tarefa.

   ```powershell
   Set-Location E:\Development\tibia\canary-bots-with-cast\deployment\browser\otclient-1525\autostart
   .\install-task.ps1 -WhatIf
   .\install-task.ps1
   ```

   A tarefa **Canary WSL - iniciar OTClient Web** roda sem elevação e sem
   janela. A cópia instalada do script e o log ficam em
   `%LOCALAPPDATA%\Canary\autostart`. O instalador preserva qualquer
   tarefa ou script que já exista nesse destino. O acesso pelo caminho de
   rede do WSL pode exigir assinatura de scripts conforme a política local.

## Como funciona

- O serviço `otclient-web` pertence ao projeto `canary-bots-wsl`. O
  [Compose](compose.yaml) publica somente `127.0.0.1:18725`, monta os arquivos
  em leitura e usa `restart: unless-stopped`. O [Dockerfile](image/Dockerfile)
  adapta a escuta interna, o login para `web:80/login.php` e o mapa para
  `game:7172`. A origem do navegador e o endereço anunciado pelo jogo
  continuam em loopback.
- Ao entrar no Windows, [o auxiliar](start-otclient-web.ps1) confere o projeto,
  os serviços, a porta e o caminho do Compose. Aguarda o jogo e o site em
  execução antes de iniciar o cliente criado ou recuperar um erro de partida.
  O Docker pode reiniciar o cliente antes do jogo terminar de carregar.
  A saúde da página indica que o cliente responde. Para entrar no mundo,
  o login e o jogo também precisam estar prontos.
- O auxiliar termina quando a página está pronta. Em caso de porta ocupada
  ele aguarda sem fechar processos. Para as outras esperas, faz até 180
  tentativas com intervalos de dez segundos. O Agendador permite três novas
  execuções após falha, com dois minutos de intervalo.

## Diagnóstico

No PowerShell, consulte o estado sem iniciar nada.

```powershell
$task = 'Canary WSL - iniciar OTClient Web'
Get-ScheduledTask -TaskName $task
& "$env:LOCALAPPDATA\Canary\autostart\start-otclient-web.ps1" -CheckOnly
Get-Content "$env:LOCALAPPDATA\Canary\autostart\otclient-web.log" -Tail 10
docker ps -a --filter name=canary-bots-wsl-otclient-web-1
```

| Estado do auxiliar | O que conferir |
| --- | --- |
| `Ready` | Abra o endereço local. O Agendador pode mostrar a tarefa como pronta para a próxima execução. |
| `WaitForPort` | Verifique se o cliente manual ainda está aberto. A tarefa aguarda para preservar a sessão. |
| `WaitForDocker` ou `WaitForCanary` | Confira o Ubuntu, o contexto `desktop-linux`, os containers e os [serviços do Canary](../../../wsl/README.md#operação). |
| `StartPending`, `WaitForHealth` ou `Timeout` | Confira a montagem de `public/`, o manifesto e `docker logs --timestamps --tail 30 canary-bots-wsl-otclient-web-1`. |
| `StoppedByOperator` | O container saiu sem erro de partida. A tarefa respeita a parada. |
| `UnexpectedService` | Compare os nomes, os rótulos, o arquivo Compose e o vínculo da porta com esta instalação. |

Para retomar após uma parada manual, use o Ubuntu com a porta livre.

```bash
cd ~/canary-bots-wsl/deployment/browser/otclient-1525
docker compose up -d --no-deps --no-build --pull never --no-recreate otclient-web
docker compose ps otclient-web
```

## Voltar ao modo manual ou atualizar

Faça logout antes de parar o cliente. No PowerShell, desative a tarefa
complementar e pare somente o container do navegador.

```powershell
$task = 'Canary WSL - iniciar OTClient Web'
Disable-ScheduledTask -TaskName $task
Stop-ScheduledTask -TaskName $task
docker stop canary-bots-wsl-otclient-web-1
```

Agora você pode usar [o atalho manual](../README.md#preparar-o-navegador-uma-vez).
Para voltar ao automático, feche o cliente manual após sair do jogo, use
`Enable-ScheduledTask -TaskName $task` e execute o comando de retomada no Ubuntu.

Para atualizar o pacote ou trocar a chave pública, gere `runtime/local`
novamente. Prepare a revisão em uma pasta nova com
`bash autostart/stage.sh "$HOME/otclient-web-candidato"` a partir da pasta
do cliente. Valide o manifesto e preserve a pasta anterior para reversão.
Com a tarefa desativada e o cliente parado, coloque a nova pasta no caminho
da instalação inicial. Refaça o build e aplique a atualização com
`docker compose up -d --no-deps --no-build --pull never otclient-web`.
Se o auxiliar mudou, atualize a cópia de `start-otclient-web.ps1` em
`%LOCALAPPDATA%\Canary\autostart` antes de reativar a tarefa. Para reverter,
volte à pasta, à imagem e ao auxiliar anteriores com o mesmo procedimento.
Preserve os demais serviços do projeto, inclusive quando o Compose avisar
que há containers de outros arquivos de configuração.

## Verificação

No checkout do Windows, rode `.\test-autostart.ps1` nesta pasta para
simular as decisões sem usar Docker ou o Agendador. No Ubuntu, execute
`bash test-stage.sh` para testar o empacotamento da revisão commitada com
arquivos de exemplo e validar o Compose sem iniciar serviços.
