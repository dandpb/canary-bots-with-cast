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
