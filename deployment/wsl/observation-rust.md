# Coleta de uma janela de até 24 horas

`canary-observe` é um processo opcional no host Linux da implantação WSL.
O serviço existente continua responsável pelos relatórios especializados.
O binário novo não instala timers nem substitui os arquivos do acompanhamento em curso.
O host precisa do Docker, do utilitário GNU `timeout` e de espaço em `/dev/shm`
para as cópias de estado e de custos. A imagem do worker inclui o executável
para reprodução offline. Execute a coleta ao vivo no host, onde o Docker já está disponível.
A coleta não envia comandos ao jogo nem faz chamadas a provedores.

A partir da raiz do repositório, use um diretório privado **novo** e guarde o instante inicial.
Na retomada, repita apenas o comando do coletor com os mesmos parâmetros.

```sh
cargo build --release --locked --manifest-path deployment/brain/v2/Cargo.toml --bin canary-observe
bin=deployment/brain/v2/target/release/canary-observe
start=$(date +%s)
dir="$HOME/.local/state/observe-$start"
"$bin" --directory "$dir" --start "$start"
python3 deployment/wsl/observation_report.py "$dir"
```

`--once` executa o minuto corrente se ainda estiver pendente.
Para um ensaio curto use `--seconds 180` em todas as chamadas da mesma janela.
Para reproduzir uma captura, acrescente `--replay-snapshot /caminho/copia.db`
em **outro diretório**. Para bancos separados, acrescente também
`--replay-ledger /caminho/ledger.sqlite3`. Sem essa opção, a reprodução interpreta
a cópia como banco único. Use cópias SQLite fechadas, autônomas, sem WAL pendente.
Esse modo não consulta os serviços. Uma reprodução não comprova cobertura no tempo.

## Contrato v1

* O relógio do host em segundos Unix governa a janela semiaberta de 86.400 segundos
  por padrão. A coleta fecha entre 12 e 99 segundos depois do fim, para consultar
  a liquidação tardia das chamadas iniciadas dentro da janela. Essa leitura não estende
  os filtros de chamadas, mortes e episódios. XP e nível são leituras instantâneas.
* O arquivo privado `metrics.db` guarda a janela e uma linha por minuto em
  `samples(slot,at,data)`. O maior slot confirmado é o cursor. Um lock exclusivo impede
  coletores concorrentes. A confirmação da amostra e das projeções ocorre na mesma
  transação. Reiniciar não preenche lacunas. O fechamento usa um slot separado.
* O JSON de cada amostra contém `at`, `deep`, `sources` com o início por fonte,
  `errors` e apenas as leituras obtidas. Os serviços identificam a revisão quando
  disponível, imagem, instância, início, reinícios e saúde. Se o inventário mudar
  durante uma leitura, o coletor descarta os valores e registra a falha.
* A coleta simples lê o inventário, a API local do Brain (8091) e os valores salvos
  de Grizzle no MariaDB em transação de leitura. A primeira coleta, a retomada após
  lacuna, as coletas a cada três minutos e o fechamento também consultam o painel
  (8092), o total nativo (7173), os recursos do Brain e as duas cópias publicadas
  pelo monitor. O estado, os episódios e o aprendizado vêm de `state.sqlite3`.
  As chamadas e os totais mensais vêm de `ledger.sqlite3`, mesmo quando o worker
  usa banco único. Se uma das cópias faltar ou estiver inválida, o coletor registra
  o erro de snapshot e tenta de novo no próximo minuto. O censo do painel fornece
  a divisão entre humanos e bots.
* A primeira cópia válida fixa os episódios anteriores ainda abertos em `handover`.
  Inicie no começo da campanha. Uma primeira leitura tardia não reconstrói episódios
  já encerrados ou removidos. A cópia não possui um cursor incremental confiável.
  Cada consulta relê os registros retidos. As tabelas `calls` e `episodes` preservam
  IDs já arquivados, atualizam pendências e evitam duplicação. `policies` guarda
  observações por instante. As tabelas representam a janela inteira, inclusive
  recibos recuperados depois de uma troca de imagem. Não atribua esses totais ao
  processo que acabou de iniciar. O relatório segmenta apenas as amostras observadas.
* O relatório lê uma transação consistente. `gaps` lista intervalos sem amostras,
  `errors` separa falhas de fonte, saúde e divergências de totais. `complete` exige
  fechamento, cobertura e ausência dessas falhas. Confira separadamente as reservas
  pendentes e a idade das observações. Valores de XP, mortes e gastos são cumulativos.
  Não some os mesmos contadores entre amostras.

## Validação antes de substituir o coletor

Execute os testes de retomada e de relatório. Compare uma cópia congelada com
a referência Python, depois acompanhe uma janela completa em paralelo, mantendo
saídas separadas. Confira falhas, lacunas, XP, mortes, gastos, episódios e mudanças
de instância. Meça também o custo dos processos Docker. Para encerrar o ensaio,
pare apenas o novo processo e preserve o diretório privado. Não publique suas saídas.

```sh
cargo test --release --locked --manifest-path deployment/brain/v2/Cargo.toml --bin canary-observe
python3 -B deployment/wsl/test_observation_report.py
```
