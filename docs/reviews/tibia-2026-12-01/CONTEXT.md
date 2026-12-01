# Domínio do Tibia

Vocabulário dos dois projetos que permitem jogar, povoar e observar o mesmo mundo. Os termos estão agrupados pelo contexto em que têm significado.

## Mundo e população

**Personagem**\
Identidade que acumula nível, experiência, posses e histórico no mundo. Uma conta pode ter vários personagens.

**Conta**\
Titular do acesso a um conjunto de personagens. No domínio de população, vários bots podem pertencer a uma conta.

**Mundo**\
Instância compartilhada onde personagens, criaturas e objetos interagem sob as mesmas regras. O mapa descreve sua geografia e o pacote de conteúdo define, entre outras coisas, seus habitantes e missões.

**Bot de população**\
Personagem do mundo cuja atividade é conduzida pelo jogo e que pode receber objetivos. Conserva sua identidade e progressão ao hibernar.

**Bot acordado**\
Bot de população presente no mundo simulado, em condições de interagir. Estar acordado, por si só, não indica quem escolhe seu objetivo.

**Bot hibernado**\
Bot de população retirado temporariamente do mapa ativo. Pode continuar sua tarefa de forma simplificada e continuar contado na população anunciada pelo mundo.

**Grupo de aventura (party)**\
Grupo de personagens que pode compartilhar objetivos e experiência. A presença de um líder humano muda quem pode orientar os bots do grupo.

**Progresso do personagem**\
Experiência, atributos, bens e registros de jogo do personagem. A tarefa em curso de um bot tem um ciclo próprio de retomada.

**Vocação**\
Especialização do personagem que determina sua progressão de atributos e acesso a habilidades. Uma promoção representa uma evolução daquela vocação.

**Diário de quests**\
Catálogo que apresenta ao jogador as missões e o progresso que o mundo reconhece. A execução de uma etapa pode depender de uma conversa, de um item ou de um local do mapa.

**Task Board**\
Quadro que oferece tarefas ao personagem, acompanha seu progresso e concede as recompensas previstas para as metas alcançadas.

## Bens, serviços e comércio

**Oferta de mercado**\
Proposta de compra ou venda de um item no Market, com quantidade, preço e validade. O tier faz parte da distinção entre itens negociáveis.

**Oferta de loja**\
Produto ou serviço anunciado pela Game Store, com identidade, preço e condições de entrega. Consumíveis podem distinguir quantidade de unidades e número de cargas.

**Ordem de loja**\
Registro de uma compra na Game Store que permite acompanhar reserva, entrega e eventual reconciliação.
_Evitar_: “oferta” para nomear a compra já iniciada.

**Compra de reabastecimento**\
Compra de suprimentos de um NPC pelo personagem para continuar uma atividade. O aumento dos suprimentos permite verificar se a compra teve efeito.

## Autonomia e aprendizado

**Observação**\
Retrato de um bot e de sua situação no mundo em um instante. Inclui condições que podem mudar antes de ele agir.

**Candidato**\
Opção de ação que o mundo oferece ao bot em determinada situação. Pode indicar uma caça, reabastecimento, preferência por um alvo ou continuidade da atividade atual.

**Decisão**\
Escolha de como responder a uma observação. Pode vir de um modelo ou de uma regra local e pode consistir em continuar a atividade atual.

**Intenção**\
Pedido de aplicar uma escolha a um bot. Sua emissão ainda deixa em aberto a aceitação pelo mundo e o resultado da tarefa.

**Recibo de execução**\
Resposta do mundo sobre a situação de uma intenção. Um recibo terminal encerra a tentativa e permite atribuir o resultado correspondente.

**Episódio**\
Recorte de uma tentativa que reúne evidências sobre o objetivo e seu desfecho. Sua utilidade depende das observações e dos resultados que foram registrados.

**Recompensa de aprendizado**\
Valor atribuído ao resultado observado de uma tentativa, usado para orientar escolhas futuras em situações semelhantes.

**Orientação do operador**\
Conselho que o operador pede para guardar e considerar em conversas ou decisões futuras. Tem autoria e pode ser removido.

**Rodízio de autonomia**\
Seleção temporária de bots acordados e elegíveis para receber objetivos do Brain. Uma vaga no rodízio e uma vaga na população representam compromissos diferentes.

**Objetivo**\
Resultado de jogo que orienta a atividade de um bot, como acompanhar o líder, concluir uma caça ou voltar abastecido. O mesmo objetivo pode admitir várias tentativas.

**Autoridade sobre o objetivo**\
Direito vigente de orientar a atividade de um bot. Entrada em party, transferência de liderança ou expiração podem alterar essa autoridade enquanto uma escolha está em andamento.

## Cliente e observação

**Espectador de cast**\
Pessoa que acompanha a perspectiva de um personagem transmitindo ao vivo. A audiência e a população de personagens têm contagens com significados próprios.

**Âncora de atividade**\
Presença no mapa que ajuda a determinar quais bots ao redor devem permanecer acordados. Um personagem humano ou um bot que esteja sendo assistido pode servir de âncora.

**Replay de pacotes**\
Reprodução, no cliente, de uma sequência de mensagens gravadas durante uma sessão de jogo.

**Replay de episódios**\
Consulta cronológica às observações, decisões e resultados registrados para uma sessão acompanhada pelo Brain.
_Evitar_: “replay” sem qualificação quando o leitor também puder esperar uma gravação visual.

**Cena ilustrada**\
Representação visual associada a um episódio para facilitar sua leitura. A posição, as ações e os resultados observados exigem evidência da sessão.

**População anunciada**\
Total que um mundo divulga como online segundo suas regras de visibilidade. Pode incluir bots hibernados.
_Evitar_: “jogadores humanos” como sinônimo do total online.

**Censo de população**\
Contagem da composição da população para um instante e uma fonte identificáveis. Distinguir personagens humanos, bots acordados, bots hibernados e âncoras permite interpretar o total.

**Posição observada**\
Local de um personagem conforme uma fonte em determinado instante. O mapa salvo e uma observação durante a caça podem descrever instantes distintos do mesmo personagem.

**Partida de avaliação**\
Sessão executada sob condições definidas para medir um controlador. Sua comparação com outras partidas depende de duração, estado inicial e evidência de encerramento compatíveis.
