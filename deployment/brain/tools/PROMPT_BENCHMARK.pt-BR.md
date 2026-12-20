# Como comparar mudanças no Brain

O ensaio prepara os pedidos do provedor OpenAI direto em memória, antes do envio. Não abre cliente HTTP, socket de jogo, credencial ou banco de gastos. As medições de resposta entram separadamente. O relatório inicial mostra os pedidos e as regras que conseguimos verificar sem inferência.

## Reproduzir a comparação

No Ubuntu, use o ambiente de desenvolvimento do [Brain](../README.md#verification) a partir de `deployment/brain`. Para usar a mesma referência desta entrega, extraia a versão anterior do worker de um commit confiável. Para uma mudança futura, escolha como base o commit que deseja comparar. A letra A identifica a referência fornecida pelo operador. Confira o hash do worker no relatório.

```bash
set -eu
lab=$(mktemp -d)
base=5f38216f81d57b5e6ffe09fbd4be8276083137fa
git -C ../.. archive "$base":deployment/brain/src | tar -xf - -C "$lab"
PYTHONPATH="$lab" python -m tools.prompt_benchmark prepare --variant A --repeat 3 --out "$lab/A.json"
export PYTHONPATH=src
for v in B C D; do
  python -m tools.prompt_benchmark prepare --variant "$v" --repeat 3 --out "$lab/$v.json"
done
python -m tools.prompt_report --packets "$lab"/[ABCD].json --out "$lab/report"
cat "$lab/report/README.md"
```

Cada repetição gira a ordem das opções. São 60 situações distintas, com 180 apresentações por variante. Para isolar uma tarefa, passe o mesmo `--group` a cada comando `prepare`. O programa recusa sobrescrever arquivos. Os parâmetros de cada cenário estão em [prompt_cases.json](prompt_cases.json).

| Grupo | Casos | O que observar |
|---|---:|---|
| `survival` | 8 | Risco, alvo e continuidade de trabalho seguro |
| `supplies` | 8 | Necessidade de compra e candidato único |
| `hunts` | 8 | Nível, preferência e resultados anteriores |
| `orders` | 8 | Gírias, direção da caça e ordens imediatas |
| `ambiguity` | 8 | Perguntas, adiamentos, autorização e esclarecimento |
| `planning` | 6 | Pedido de conselho, sequência, negação e esforço explícito |
| `dialogue` | 6 | Resposta breve ancorada no estado e na memória |
| `reflection` | 8 | Progresso parcial e conclusão confirmada pelo servidor |

## O que cada variante muda

- **A** usa o código importado da referência. Para a revisão acima, o ensaio reproduz os gatilhos de palavras que precediam a função `planning_signals`.
- **B** usa os prompts e o roteamento do checkout. Mantém os limites por tipo de chamada. A comparação com A inclui o efeito do roteamento.
- **C** usa B e testa no pacote de Responses as conversas de `dialogue` com esforço `none` e 384 tokens, reflexões com `none` e 192, planejamento profundo com `high` e 2.048. Um pedido explícito de `effort max` conserva `max` e 4.096. A categoria do ensaio escolhe o perfil de teste. O worker não conhece essa categoria.
- **D** usa C e substitui as oito reflexões pelo formatador factual local. Compare esses textos com os critérios antes de considerar a substituição no jogo.

O ensaio começa com candidatos já oferecidos e autoridade definida pela fixture. Exercita a montagem de pedidos, sem simular o mundo ou aplicar objetivos. Para uma rota de diálogo com dois pedidos, use o segundo somente se a classificação encaminhar para conversa ou falhar de modo recuperável. Respeite a interrupção por falta de orçamento. Bytes de JSON e limites de saída não informam o consumo real.

## Incluir a E e os casos inéditos

A E é experimental e fica desativada no servidor. A comparação passa pela mesma fronteira de pedidos. As decisões de E usam os dados da observação e a mensagem, sem consultar o gabarito ou o nome do grupo para escolher os limites de diálogo. Nos modos de ação automática, conversa e reflexão, veja os módulos [experimental_actions](../src/canary_brain/experimental_actions.py), [experimental_router](../src/canary_brain/experimental_router.py) e [experimental_dialogue](../src/canary_brain/experimental_dialogue.py).

- O módulo de ações trata prioridades locais de recuo e reposição e separa a escolha de caça ociosa da preservação de trabalho em andamento.
- O roteador resolve ordens diretas reconhecidas entre as opções oferecidas. Uma pergunta local de esclarecimento conserva o objetivo atual. Nas demais situações, consulte os pedidos efetivamente presentes no pacote.
- A conversa identifica as unidades de vida e mana, distingue saldo de compra e retorno, e preserva o pedido explícito de esforço máximo. A reflexão local descreve os resultados confirmados pelo servidor.

Para comparar cinco variantes, use um diretório novo e, após extrair a referência como no primeiro exemplo, rode os comandos a seguir. O parâmetro `--include-holdout` acrescenta [24 casos reservados](prompt_holdout.json) aos 60 originais. Sem ele, o conjunto original permanece inalterado.

```bash
PYTHONPATH="$lab" python -m tools.prompt_benchmark prepare --include-holdout --variant A --repeat 3 --out "$lab/A.json"
export PYTHONPATH=src
for v in B C D E; do
  python -m tools.prompt_benchmark prepare --include-holdout --variant "$v" --repeat 3 --out "$lab/$v.json"
done
python -m tools.prompt_report --packets "$lab"/[ABCDE].json --out "$lab/report"
```

São 1.260 tarefas pareadas. Para pontuar, use `[ABCDE]` no lugar de `[ABCD]` no comando abaixo. Avalie também apenas os casos reservados, filtrando os pacotes por ID de `prompt_holdout.json` e as respostas pelos respectivos `packet_sha256`. Depois da primeira análise, esses casos passam a servir como regressão. Reserve novos exemplos antes de fazer outra rodada de ajustes.

Em pacotes sem pedidos, registre a proposta de `local_candidate` ou `continue` para reflexão, a rota de `local_route` quando presente e o veredito sobre `local_reply`. A rota é o caminho percorrido. Uma ação correta obtida por conversa ainda pode falhar no critério de ordem direta. Relate também o acerto de ação e texto sem o requisito de rota ou sinais.

## Rodar a F e comparar seis variantes

A F acrescenta verificações de elegibilidade e estoque por rota, interpretação de destino e alvo em conjunto, comparação de andares e motivos de falha no relato local. Reutiliza partes da E. Ambas ficam disponíveis somente no ensaio. Os módulos são [ações](../src/canary_brain/variant_f_actions.py), [roteamento](../src/canary_brain/variant_f_router.py) e [diálogo](../src/canary_brain/variant_f_dialogue.py).

O parâmetro `--include-unseen` combina os 60 casos originais, os 24 reservados na rodada E e mais [24 inéditos da rodada F](prompt_unseen.json). São 108 situações e 1.944 tarefas ao testar seis variantes em três ordens. Uma tarefa pode exigir zero, uma ou duas chamadas. Para gerar os pacotes offline, execute a partir de `deployment/brain` no ambiente do Brain.

```bash
set -eu
lab=$(mktemp -d)
base=5f38216f81d57b5e6ffe09fbd4be8276083137fa
git -C ../.. archive "$base":deployment/brain/src | tar -xf - -C "$lab"
PYTHONPATH="$lab" python -m tools.prompt_benchmark prepare --include-unseen --variant A --repeat 3 --out "$lab/A.json"
export PYTHONPATH=src
for v in B C D E F; do
  python -m tools.prompt_benchmark prepare --include-unseen --variant "$v" --repeat 3 --out "$lab/$v.json"
done
python -m tools.prompt_report --packets "$lab"/[ABCDEF].json --out "$lab/report"
```

Ao pontuar, substitua o seletor de arquivos pelo mesmo `[ABCDEF]` usado acima. Para isolar os inéditos, filtre os pacotes pelos IDs de `prompt_unseen.json` e as respostas por `packet_sha256`. Verifique 72 tarefas por variante nesse recorte. As três permutações de cada situação são dependentes. Compare a média de latência, o p95 e a proporção de tarefas locais. Uma mediana pequena pode refletir a frequência de decisões sem rede.

Use `python -m pytest -q tests/test_prompt_f.py tests/test_variant_f*.py` para exercitar os componentes da F sem inferência.

## Comparar a G com as seis anteriores

A G usa [métricas de rota](../src/canary_brain/variant_g_metrics.py), [requisitos e classificação](../src/canary_brain/variant_g_actions.py), [validação das ordens](../src/canary_brain/variant_g_router.py) e [contexto de planejamento](../src/canary_brain/variant_g_dialogue.py). Continua restrita ao ensaio. A leitura de requisitos reconhece padrões textuais e depende dos dados fornecidos pelo servidor. O cálculo de XP por minuto exige progresso observado, conclusão e duração válida.

Use `--include-challenge` para acrescentar [24 cenários da G](prompt_challenge.json) aos 108 conhecidos. O escopo menor de cada opção anterior continua disponível. A partir de `deployment/brain`, no ambiente do Brain, faça uma preparação sem acesso à API.

```bash
set -eu
lab=$(mktemp -d)
base=5f38216f81d57b5e6ffe09fbd4be8276083137fa
git -C ../.. archive "$base":deployment/brain/src | tar -xf - -C "$lab"
PYTHONPATH="$lab" python -m tools.prompt_benchmark prepare --include-challenge --variant A --repeat 3 --out "$lab/A.json"
export PYTHONPATH=src
for v in B C D E F G; do
  python -m tools.prompt_benchmark prepare --include-challenge --variant "$v" --repeat 3 --out "$lab/$v.json"
done
python -m tools.prompt_report --packets "$lab"/[ABCDEFG].json --out "$lab/report"
```

O ensaio completo tem 2.772 tarefas, com 396 por variante. Para pontuar todas, use `[ABCDEFG]` na comparação abaixo. Para medir generalização, filtre os pacotes pelos IDs de `prompt_challenge.json` e as respostas pelos hashes dos pacotes selecionados. Confira 72 tarefas por variante nesse recorte. Relate os 108 casos conhecidos separadamente e compare as três apresentações de cada caso em conjunto. O número de chamadas varia conforme a quantidade de resoluções locais e o uso da segunda etapa de diálogo.

Execute os testes específicos com `python -m pytest -q tests/test_prompt_g.py tests/test_variant_g*.py`.

## Pontuar respostas

Para uma coleta autorizada, mantenha o ledger compartilhado, a rota e o modelo identificados, sem reenvio automático. O ensaio não fornece um caminho de envio pago. Encaminhe ao modelo somente o `body` do pedido devido. Separe os critérios da entrada e peça a alguém que avalie as respostas sem ver a variante. Reserve exemplos inéditos para confirmar qualquer melhora.

Complete uma linha de `report/answers.json` por pacote, inclusive nos erros. Preserve o identificador do pacote. Use `candidate_id` para a proposta observada, `continue` se não há ação nova e `null` para falha sem proposta. Em ordens e ambiguidades informe `route` como `act`, `clarify` ou `converse`. Registre em `rubric_pass` se o texto cumpriu todos os critérios do cenário. Sem veredito, o texto correto quanto à ação permanece pendente. Para ações automáticas o critério pontuado é o candidato.

Informe `timeout` como booleano. Em `elapsed_ms`, meça do início da tarefa até a resposta ou expiração, incluindo fila e chamadas condicionais. Some os contadores de todas as chamadas em `input_tokens`, `cached_tokens`, `output_tokens` e `reasoning_tokens`. Cache e raciocínio já estão nos totais correspondentes. Use o gasto liquidado em `spent_nanousd` (1 US$ equivale a 1 bilhão de nanodólares). Mantenha `null` quando faltar informação, inclusive para reservas pendentes.

```bash
python -m tools.prompt_benchmark score --packets "$lab"/[ABCD].json \
  --answers "$lab/report/answers.json" > "$lab/scores.json"
```

O comparador exige os mesmos pares de caso e repetição e mostra a diferença de cada variante em relação a A. Revise primeiro as ações indevidas, os erros e as expirações. Compare custo por acerto, tokens e p50/p95 só quando houver dados completos. Com amostras pequenas, percentis são descritivos. Nunca atribua ganho de qualidade a uma redução de tamanho do pedido.

## Validar os componentes separadamente

```bash
python -m pytest -q tests/test_intent_routing.py tests/test_decision2.py
python -m pytest -q tests/test_prompt_contracts.py tests/test_prompt_gateway.py
python -m pytest -q tests/test_prompt_benchmark.py tests/test_prompt_metrics.py tests/test_prompt_report.py
python -m pytest -q tests/test_prompt_jev.py
python tools/jev_experiments.py all --grounded
```

O último comando roda os controles locais. O perfil experimental Jev avalia compatibilidade por rota, separa estado, progresso e causa nas alegações e pontua narrativa, consequência e novidade nos replays. O modo histórico continua disponível sem `--grounded`.

No LiteLLM, `decision_prompt` admite `legacy` (padrão) e `priorities`. O segundo usa as prioridades comuns às decisões diretas. Somente uma rota de Responses OpenAI Luna aceita `objective_reasoning_effort` e `reflection_reasoning_effort` com `none` ou `low`. A primeira opção afeta todas as propostas rotineiras dessa rota, inclusive replanejamento. Com essa opção explícita, um pedido profundo mantém `max`. Sem as opções, permanece a regra legada de `reasoning`. Um esforço omitido entrega a escolha ao provedor.

Confira `gateway.sent_reasoning_effort` e `gateway.sent_max_output_tokens` no registro. Eles descrevem o envio ao gateway. O provedor pode aplicar padrões próprios. Os limites do ensaio C e a formatação local de D não alteram automaticamente o worker. As escolhas do piloto M5 continuam dependendo de seu manifesto validado.
