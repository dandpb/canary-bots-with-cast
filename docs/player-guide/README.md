# Guia de iniciantes do Canary

Abra [o guia interativo](index.html) no navegador a partir de uma cópia do repositório. Para imprimir, use a [edição A4](guia-de-iniciantes-publico.pdf). O guia funciona offline e inclui as cinco vocações, esquemas animados de magias e ataques, o bestiário, o mapa por andar, o catálogo de rotas, uma lista de suprimentos, o simulador de mercado e dois vídeos com legendas em português.

O [passo a passo do Monk](index.html#rota-monk) mostra a criação no MyAAC, o santuário em Dawnport e a chegada a Blue Valley. Use os atalhos do atlas para localizar Manop, Enpa Rudra e Enpa-Deia Pema.

O [catálogo de itens e equipamentos](index.html#itens) permite buscar pelo nome em inglês ou pelo ID no Canary. As fichas mostram atributos, vocações, níveis, NPCs que vendem ou compram, preços e moedas e criaturas que deixam o item. Coordenadas de spawns confirmados abrem no atlas quando cobertas pelo minimapa.

Para planejar uma venda, selecione **Vender para NPCs** e uma região. A ficha informa quais NPCs compram o item, o valor que pagam, a moeda e a posição conhecida. As regiões são estimadas pela proximidade de templos, depósitos e lojas do atlas.

Para ler em outra máquina, gere o ZIP a partir da raiz do repositório e extraia todo o conteúdo no destino.

```sh
python docs/player-guide/tools/package_guide.py guia-canary-offline.zip
```

Abra `index.html` na pasta extraída. O ZIP público inclui o PDF, os vídeos, os 16 andares do mapa e os ícones de categoria. Os quadros extraídos do OTClient ficam de fora por padrão.

## Imagens, vídeos e impressão

A capa foi gerada para este guia. As demonstrações táticas são desenhadas no navegador. Os sprites de itens, vocações, monstros e magias são quadros dos assets do cliente 15.25, a arte de Tibia da CipSoft. Os vídeos combinam telas explicativas, diagramas e áudio sintetizado. O vídeo da primeira caça e a página de Thais no PDF usam o minimapa [tibia-map-data](https://github.com/tibiamaps/tibia-map-data), de Mathias Bynens e colaboradores. A [licença MIT da cartografia](../../deployment/web/voxel-explorer/public/data/LICENSE-map.txt) acompanha os mapas do ZIP e o PDF traz os termos na página de créditos. Os [avisos do repositório](../../THIRD_PARTY_NOTICES.md) documentam também as fontes do catálogo das caças.

Para refazer a edição A4 pública, execute `python docs/player-guide/tools/build_pdf.py` com Pillow e ReportLab. Para refazer os vídeos e suas capas, use `python docs/player-guide/tools/render_videos.py` com Pillow e imageio-ffmpeg. O gerador usa as fontes presentes no Windows ou DejaVu no Linux.

## Fontes do guia

- O catálogo de itens usa [items.xml](../../data/items/items.xml), o [script de poções](../../data/scripts/actions/items/potions.lua), as listas estáticas dos [NPCs](../../data-otservbr-global/npc/) e dos [monstros](../../data-otservbr-global/monster/) e os [spawns principais](../../data-otservbr-global/world/). Inclui registros de cenário. Comércio dinâmico, recompensas de missões, spawns temporários e itens colocados diretamente no mapa ficam fora do levantamento. Execute `python docs/player-guide/tools/build_item_data.py` para regenerar o catálogo.

- Os [dados autorais](../../data/bot/authored/) fornecem rotas, nomes de monstros e faixas usadas pelos bots. São referências para explorar o jogo. O minimapa do cliente e o acesso no mundo em uso governam a caminhada.
- O [guia do cliente](../../deployment/client/README.md) documenta os endereços de login, o protocolo e o cast. O [guia do Brain](../../deployment/brain/README.md) descreve os pedidos, quem pode dar objetivos e as condições para executá-los.
- O [pedido de casa de bot](../../data/scripts/talkactions/player/bot_house.lua), as [ofertas no servidor](../../src/game/game.cpp) e o [World Map](../../deployment/web/plugins/worldmap/README.md) registram os contratos do fork.
- A tabela de magias usa os [scripts de feitiço](../../data/scripts/spells/) e as [vocações](../../data/XML/vocations.xml). O bestiário junta os [alvos de caça](../../data/bot/authored/hunt_targets.csv) aos [monstros do datapack](../../data-otservbr-global/monster/). As rotas registram alvos do catálogo. Disponibilidade e distribuição variam no mundo em uso.

Use `python docs/player-guide/tools/build_map_data.py` depois de mudar os CSVs ou marcos e `python docs/player-guide/tools/build_monster_data.py` depois de atualizar alvos ou definições dos monstros. Os geradores de PDF e vídeo ficam em [`tools/`](tools/).

## Visuais da sua instalação do OTClient

O catálogo, as cinco vocações, o bestiário e a tabela de magias mostram os quadros originais do cliente 15.25. Os exportadores leem a instalação vizinha em `tibia-otclient/data/things/1525/` com Pillow e gravam o resultado em `assets/native/` e nos manifestos `assets/native-*.js`. Instale Pillow e ReportLab. Com os dois repositórios lado a lado, execute a partir da raiz do Canary.

```sh
python docs/player-guide/tools/build_item_sprites.py
python docs/player-guide/tools/native_monsters.py
python docs/player-guide/tools/native_spells.py
python docs/player-guide/tools/build_pdf.py --with-client-assets
python docs/player-guide/tools/package_guide.py --with-client-assets guia-canary-local.zip
```

`build_item_sprites.py` renderiza o primeiro quadro de cada item do catálogo e os avatares das vocações, reúne os quadros distintos em folhas PNG e grava o índice `assets/native-items.js`. Itens sem aparência no cliente usam o ícone de categoria de `build_item_icons.py`. Rode o exportador de itens depois de regenerar o catálogo, e os de bestiário e magias depois de atualizar alvos, monstros ou a instalação.

O ZIP local contém o PDF ilustrado e os três catálogos. Extraia tudo e abra `index.html` no navegador. Use essa edição apenas na sua instalação privada.

Para pré-visualizar a partir da instalação no próprio checkout, execute o servidor local com Python e Pillow.

```sh
python docs/player-guide/tools/serve_item_sprites.py
```

Abra [o catálogo](http://127.0.0.1:8765/docs/player-guide/index.html#itens). O servidor usa os manifestos presentes e pode gerar sprites de itens e vocações sob demanda. Ele lê a instalação vizinha do OTClient 15.25. Você pode indicar outro diretório com `--assets`.

Para ler no checkout com o PDF ilustrado, gere `index-local.html`.

```sh
python docs/player-guide/tools/package_guide.py --local-html
```

Abra `docs/player-guide/index-local.html`. A prévia **Visual original** permite examinar os quadros de cada sequência ao lado do esquema tático. Quando o catálogo do servidor não identifica uma aparência, a ficha informa a falta desse vínculo.

Os quadros do cliente, os três manifestos de aparências, o HTML local e o PDF ilustrado `guia-de-iniciantes.pdf` ficam fora do Git. A convenção sobre os assets do cliente está no [guia do cliente de navegador](../../deployment/browser/README.md).
