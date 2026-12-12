# Medição de status no piloto WSL

Use a partir da raiz do repositório no Ubuntu WSL, com o piloto de `release_pilot.py` em execução. Ajuste `PILOT` para a pasta privada da rodada. Para repetir a medição, escolha um novo arquivo. O comando recusa sobrescrever evidências.

```sh
PILOT="$HOME/.local/state/tibia1212/pilot"
python3 -B deployment/wsl/qa_status.py --pilot-root "$PILOT" --output "$PILOT/status-interno-01.json"
```

A medição padrão faz 120 consultas em cerca de três minutos, com 1,5 segundo entre os inícios e prazo de 1,2 segundo por consulta. O leitor roda dentro do contêiner do jogo de QA, usando a porta interna configurada. O comando confere a identidade do jogo e a rede isolada antes e depois da rodada.

Cada tentativa concluída é gravada imediatamente em `status-interno-01.samples.jsonl`. O resumo e a identificação do jogo ficam em `status-interno-01.json`. Se Ctrl+C ou SIGTERM interromper a coleta, confira `collector_interrupted` e as tentativas não executadas. Em uma parada abrupta, use as linhas completas do JSONL para diagnóstico. Uma rodada sem resumo válido fica inconclusiva.

Após a medição interna, confira o acesso externo com o smoke do piloto.

```sh
python3 -B deployment/wsl/smoke.py --pilot-ports 18080 17171 17172 17173
```

O smoke usa o mesmo leitor na etapa de status e verifica a porta externa `127.0.0.1:17173`. A disponibilidade dessa porta, por si só, não identifica o jogo que respondeu. O coletor e o smoke do piloto recusam execução simultânea pelo mesmo usuário WSL. Programe também as demais consultas avulsas fora da janela medida.

## Como interpretar

- `passed` só fica verdadeiro se todas as consultas previstas tiverem resposta TSQP 15.25 válida com total online e o jogo continuar o mesmo. Uma perda, interrupção do coletor ou troca do jogo resulta em saída diferente de zero. Cada amostra corresponde a uma tentativa. Não há repetição automática.
- `status_7173` reúne as contagens esperada, executada, válida, com falha e não executada. O campo `rtt_ms.n` mostra quantas respostas válidas entraram na latência até a chegada do XML completo. O p95 exige 20 respostas válidas e o p99 exige 100. Um p99 baixo pode coexistir com perdas.
- Em `samples`, confira o horário UTC, o tempo de conexão, o primeiro byte, o total recebido, a etapa e o erro. `empty` indica fechamento antes de qualquer byte. `truncated` indica fechamento antes do final do XML. Em `timeout`, use a etapa e o total recebido para distinguir espera de conexão, de envio ou de resposta. Os dados brutos do XML ficam fora do relatório.
- Para correlacionar uma falha, use o horário UTC da amostra e os logs arquivados do mesmo ID de contêiner. Preserve o arquivo original mesmo após uma repetição bem-sucedida.

Os testes abaixo simulam as respostas em memória e dispensam o Docker e o piloto.

```sh
python3 -B -m pytest -q -p no:cacheprovider deployment/wsl/test_qa_status.py deployment/wsl/test_camera_catalog.py -k 'not compose'
```
