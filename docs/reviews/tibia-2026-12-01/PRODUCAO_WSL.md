# Recibo de produção do Canary 15.25 no WSL · 1 de dezembro de 2026

Às **22:00:41 UTC (19:00:41 em Brasília)**, a implantação `canary-bots-wsl` iniciou o jogo e o Brain da release. O monitor também foi recriado e o serviço do coletor no host passou a usar o leitor de censo v2. Os containers de snapshots do monitor, Web, MariaDB e gateway LiteLLM conservaram suas identidades. Lens e ClickHouse permaneceram parados.

| Serviço recriado | Imagem anterior (prefixo SHA-256) | Imagem em produção (prefixo SHA-256) |
|---|---|---|
| Jogo AMD64 | `6090a79f5525` | `c0bc69b6f33f` |
| Brain | `3ead4cf83c74` | `183b7b44bdbd` |
| Monitor | `b3fc90c44f55` | `34531f5fd27a` |

## Cópias de segurança e restauração

Uma consulta de referência com os serviços online, às 21:43:32 UTC, encontrou Grizzle Alyronia (GUID 65001) no nível 145, com 49.402.287 XP. A consulta contou 36 itens e recipientes no inventário principal, 38 na inbox e 85 nas recompensas. Depot e stash estavam vazios.

**Fotografia online.** A cópia da base Monk/Pema começou às 21:51:14 UTC. Às 21:51:29, o ensaio concluiu a importação em MariaDB 11.4.12 e exportou novamente 19.043.044 bytes de SQL, idênticos aos do original (SHA-256 `015c86f9f095…`). O esquema tinha 91 tabelas, das quais 46 continham registros. A imagem candidata iniciou sobre essa restauração, chegou a 500 bots às 21:59:21 e saiu com código zero após o save. Grizzle manteve nível e XP nesse ensaio. A coluna `bot_state_persistence.saved_at` já existia como `TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP`.

**Fotografia final.** Depois que o jogo anterior salvou 500 jogadores em 4,632 s e encerrou, a cópia do banco com jogo e Brain parados começou às 22:00:28 UTC. A verificação de integridade às 22:01:13 confirmou o SHA-256 do SQL descompactado (`d3856141f2ae…`), seis bancos SQLite íntegros, incluindo o ledger do Brain, e a leitura integral dos arquivos de configuração e dos 291 arquivos do volume de dados do jogo. Cinco SQLite idênticos entre as cópias compartilham o mesmo conteúdo em disco. O SHA-256 do mapa montado foi `a80de1dda6a9aca3956a9d5b7fb2e0caebb451570d26853fc21beb40d5f31da2`.

## Inventário de Grizzle

Entre as consultas de 21:43 e 21:51 UTC, antes da promoção, o inventário principal passou de 36 para 32 registros. Quatro pilhas deixaram de aparecer entre as consultas, somando dois frascos vazios, 14 peixes, 19 poções fortes de mana e 19 poções supremas de vida. A observação estabelece o intervalo da mudança. O dump online da base Monk/Pema, o salvamento na parada e o dump final já mostravam os mesmos 32 registros.

O salvamento da candidata, solicitado às 22:03:19 UTC, terminou às 22:03:21 após gravar 500 personagens em 1,125 s. A consulta ao MariaDB às 22:03:39 confirmou o GUID, o nível 145 e os 49.402.287 XP de Grizzle. Os 32 registros conservaram tipos de item, recipientes-pai, posições, quantidades e cargas. A única diferença nos atributos foi a adição de 38 bytes de metadados do motor na inbox do slot 11 (`canary-bot-loadout=1454`). Por isso o hash binário do inventário passou de `3fdd77f2139f…` para `4c9ce3d23d3f…`. Mantiveram-se as 38 linhas da inbox, as 85 linhas de recompensas e os totais zero de depot e stash.

## População e saúde

O digest das 22:03:45 UTC ficou **GREEN**, sem avisos. O status nativo do protocolo 15.25 em `7173` retornou 500 online às 22:03:45 e 22:04:34. Jogo, MariaDB, Web, monitor, serviço de snapshots e gateways passaram nas verificações de saúde. O coletor registrou os horários das amostras do jogo e o painel confirmou as contagens. Às 22:03:22 havia 43 bots acordados e 457 hibernados. Pouco depois, duas leituras consecutivas registraram seis acordados e 494 hibernados.

| Censo v2 de produção (UTC) | Cadastrados | Ativos | Acordados | Hibernados | Materializados | Humanos | Bots com público real | Espectadores | Âncoras |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 22:03:58,937 | 500 | 500 | 6 | 494 | 6 | 0 | 0 | 0 | 0 |
| 22:04:16,937 | 500 | 500 | 6 | 494 | 6 | 0 | 0 | 0 | 0 |

Entre 22:03:35 e 22:04:11, o site em `8080` respondeu HTTP 200. O World Map carregou 500 posições nas duas formas de acesso local (`localhost` e `127.0.0.1`), e as listagens `@cast` e `@livestream` mostraram 500 personagens cada. As conexões TCP em `7171`, `7172` e `7173` passaram. O OTClient 15.25 abriu uma sessão de espectador de Grizzle via `@cast` às 22:04:30, recebeu três amostras válidas de mapa e encerrou a sessão às 22:04:37. O executável usado tinha SHA-256 `42af0ee045be7e4e5c4afb5a9c1c139274e46febbfd15313fddbfa57c3ececb4`.

## Brain e confirmação de ações

Às 22:02:08 UTC o painel respondeu HTTP 200. O Brain recebeu novas observações de Grizzle nas sequências 42, 123 e 202. A sequência 465, às 22:03:38, mostrou outra posição e outro piso na mesma sessão. Às 22:04:26, o próprio Grizzle iniciou uma ação cuja confirmação nativa foi `completed/preference_applied`. Outra tentativa recebeu `rejected/candidate_no_longer_eligible`. Às 22:04:59 a observação 716 tinha 0,37 s de idade, mostrava vida em 100% e confirmava o nível 145 e os 49.402.287 XP do MariaDB.

No mesmo mundo, uma ordem de reabastecimento do bot 65016 iniciou às 22:01:00 UTC. A atividade recente e o episódio registraram o mesmo `action_id` com resultado nativo `completed/supplies_bought`. Duas outras ordens chegaram a `accepted/objective_started`, e o histórico também registrou tentativas de compra que falharam no jogo. O replay de produção estava desligado.

## Recuperação pelo operador

Os arquivos de fixação de imagens ficam no conjunto privado da implantação. O jogo e o Brain usam `compose.yaml` com `active-main.json`. O monitor usa `monitor.compose.yaml` com `active-monitor.json`. Os arquivos `rollback-main.json` e `rollback-monitor.json` fixam as imagens da versão imediatamente anterior, que inclui Monk e Pema.

1. Registre as imagens e os arquivos Compose indicados pelos rótulos dos containers. Mantenha o banco disponível, solicite a parada normal do jogo, confira o salvamento e a saída com código zero e pare o Brain. Preserve os dados produzidos desde o corte em um novo ponto de recuperação.
2. Ensaie o retorno à imagem anterior com o estado salvo. Ela pode substituir o equipamento e a mochila durante a ativação de bots. Caso seja necessário voltar o estado dos dados, restaure as cópias coordenadas de MariaDB, SQLite, dados do jogo e configuração em ambiente isolado. Confira o salvamento e reconcilie o progresso posterior com o operador antes de substituir dados em uso.
3. Renderize as duas composições com os respectivos arquivos `rollback-*.json` na última posição. Confira os IDs de imagem. Use `--no-deps --no-build --pull never` para recriar somente jogo, Brain e monitor. Mantenha o executável e a biblioteca do motor de bots na imagem pareada. Reponha a versão correspondente do leitor do censo no coletor do host.
4. Valide status nativo em `7173`, população, inventário e XP de Grizzle, observações do Brain e confirmação de intenções, site, mapa, monitor e conexão de cast. O leitor compatível aceita o censo legado da imagem anterior. [Guia de operação](../../../deployment/wsl/README.md)
