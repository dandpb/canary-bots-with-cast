# Lentidão do Canary por instabilidade do relógio no WSL 2

Se andar ou atacar fica irregular até em uma conexão local, confira o relógio
do WSL. O container pode continuar saudável enquanto os temporizadores do jogo
avançam a uma velocidade irregular. Esta investigação se aplica a instalações
no Ubuntu com systemd rodando no WSL 2, inclusive com Docker Desktop.

## Como identificar

Abra o **Ubuntu no WSL** e execute estas verificações de leitura.

```bash
systemctl show systemd-timesyncd.service -p LoadState -p ActiveState -p UnitFileState
cat /sys/module/hv_utils/parameters/timesync_implicit
```

`ActiveState=active` junto de `Y` ou `1` indica que o serviço NTP do Ubuntu e a
sincronização do WSL com o host estão ativos. `LoadState=masked` e
`ActiveState=inactive` indicam que o bloqueio já está aplicado. O WSL usa a
hora do Windows como referência, enquanto `systemd-timesyncd` pode consultar
um servidor NTP externo. Quando as referências divergem, os ajustes podem
produzir saltos na hora e mudanças no ritmo do relógio monotônico usado pelo
Canary para agendar tarefas. [Documentação do Ubuntu sobre hora no WSL](https://ubuntu.com/wsl/docs/stable/explanation/time-sync/).

Enquanto o jogo apresenta o problema, rode a medição abaixo no mesmo Ubuntu.
Ela usa apenas Python 3, leva cerca de 70 segundos e compara o relógio
monotônico com a referência bruta do kernel. A segunda linha mostra o maior
salto observado na hora de parede durante a coleta.

```bash
python3 - <<'PY'
import time

def sample():
    raw = time.clock_gettime_ns(time.CLOCK_MONOTONIC_RAW)
    monotonic = time.monotonic_ns()
    return raw, monotonic, time.time_ns() - monotonic

start_raw, start_monotonic, last_offset = sample()
raw = start_raw
largest_jump = 0
while raw - start_raw < 70_000_000_000:
    time.sleep(0.2)
    raw, monotonic, offset = sample()
    largest_jump = max(largest_jump, abs(offset - last_offset))
    last_offset = offset

rate_delta = (monotonic - start_monotonic) / (raw - start_raw) - 1
print(f'Desvio do ritmo monotônico: {rate_delta:+.3%}')
print(f'Maior salto na hora de parede: {largest_jump / 1_000_000:.1f} ms')
PY
```

Um desvio de alguns pontos percentuais ou saltos de centenas de milissegundos
durante os engasgos justificam testar a correção abaixo. Se o relógio estiver
estável durante os engasgos, siga para os logs do jogo e para as verificações
do [runbook de operação](README.md#operação).

Se o parâmetro não estiver disponível ou se outra ferramenta como o Chrony gerenciar o relógio, investigue a configuração da distribuição antes de mudar serviços.

## Como corrigir e validar

Se os dois sincronizadores estão ativos, a medição mostrou instabilidade e o
Ubuntu deve seguir a hora do Windows, considere desativar a segunda fonte de hora. Antes de prosseguir, guarde os estados originais da unidade e confirme que a hora do Windows está correta. O comando interrompe o serviço do Ubuntu e impede sua reativação após o
reinício. O WSL continua sincronizando com o Windows, e a mudança pode ser
feita com o Canary em execução. [Correção do WSL](https://github.com/microsoft/WSL/pull/42427).

```bash
sudo systemctl mask --now systemd-timesyncd.service
systemctl show systemd-timesyncd.service -p LoadState -p ActiveState
```

Confira `LoadState=masked` e `ActiveState=inactive`. Dê cerca de um minuto
para o relógio estabilizar e repita a medição. Procure um desvio próximo de
zero e o desaparecimento dos saltos grandes. Teste andando e atacando no
OTClient.

## Como desfazer

Se você aplicou o bloqueio manualmente e precisa voltar a usar o serviço do
Ubuntu, remova a máscara e inicie a unidade.

```bash
sudo systemctl unmask systemd-timesyncd.service
sudo systemctl start systemd-timesyncd.service
```
