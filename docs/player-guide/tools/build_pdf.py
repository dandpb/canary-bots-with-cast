"""Build the A4 Portuguese player guide with Python, ReportLab and Pillow."""

from argparse import ArgumentParser
from html import escape
from json import JSONDecoder
from pathlib import Path

from PIL import Image, ImageEnhance
from reportlab.lib.colors import HexColor, white
from reportlab.lib.pagesizes import A4
from reportlab.lib.styles import ParagraphStyle
from reportlab.lib.utils import ImageReader
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfgen.canvas import Canvas
from reportlab.platypus import Paragraph


GUIDE = Path(__file__).resolve().parents[1]
REPO = GUIDE.parents[1]
MAP = REPO / 'deployment/web/plugins/worldmap/static/floors/floor-07.png'
COVER = GUIDE / 'assets/capa.png'
W, H = A4
LEFT = 49
BODY = W - 2 * LEFT
INK = HexColor('#172c26')
FOREST = HexColor('#2b5647')
GRAY = HexColor('#455751')
RULE = HexColor('#cbd5cb')
PALE = HexColor('#eff4ed')
GOLD = HexColor('#ad7436')
PARCHMENT = HexColor('#faf4e8')
SOURCE = 'https://github.com/dandpb/canary-bots-with-cast'

CHAPTERS = (
    ('primeiros-passos', 'Entrar e criar rotina', 'Configuração, Dawnport e chegada à cidade'),
    ('vocacoes', 'Escolher uma vocação', 'Cinco estilos de combate, habilidades e promoção'),
    ('magias', 'Usar magias', 'Palavras, nível, mana e atalho de cura'),
    ('cacas', 'Escolher e explorar caças', 'Filtro por nível, pontos da trilha e volta segura'),
    ('bestiario', 'Ler o bestiário', 'Ataques, terreno e monstros das primeiras rotas'),
    ('brain', 'Jogar com o Brain', 'Companheiros, grupo e pedidos úteis'),
    ('mercado', 'Usar o mercado', 'Comprar, vender e conferir o custo de uma oferta'),
    ('casas', 'Ter uma casa', 'Leilões, casas de bots, acesso e devolução'),
    ('mapa', 'Usar o mapa e assistir', 'Minimapa, World Map, andares e cast'),
    ('referencia', 'Consultar durante o jogo', 'Diagnóstico rápido e comandos'),
)


def command(value):
    return f'<font name="{MONO}">{value}</font>'


def source(label, path):
    view = "tree" if path.endswith("/") else "blob"
    return f'<link href="{SOURCE}/{view}/main/{path}" color="#2b5647">{label}</link>'


def native_frames(asset, variable):
    script = (GUIDE / 'assets' / asset).read_text(encoding='utf-8-sig')
    _, separator, data = script.partition(f'window.{variable} =')
    if not separator:
        raise ValueError(f'Missing {variable} in {asset}')
    return JSONDecoder().raw_decode(data.lstrip())[0]


SANS, BOLD, TITLE, MONO = 'Helvetica', 'Helvetica-Bold', 'Times-Bold', 'Courier'


class Guide:
    def __init__(self, output, with_client_assets=False):
        self.with_client_assets = with_client_assets
        self.pdf = Canvas(str(output), pagesize=A4, pageCompression=1, invariant=1)
        self.pdf.setTitle('Guia de iniciantes | Canary 15.25')
        self.pdf.setCreator('Guia de iniciantes do Canary')
        self.pdf.setAuthor('Projeto Canary Bots with Cast')
        self.pdf.setSubject('Manual em português para as primeiras sessões no Canary')
        self.pdf.setViewerPreference('PrintScaling', 'None')
        self.n = 0
        self.y = H - 61

    def label(self, value, x, y, *, face=SANS, size=10, color=INK):
        self.pdf.setFillColor(color)
        self.pdf.setFont(face, size)
        self.pdf.drawString(x, y, value)

    def line(self, x, y, right, *, color=RULE, thickness=0.65):
        self.pdf.setStrokeColor(color)
        self.pdf.setLineWidth(thickness)
        self.pdf.line(x, y, right, y)

    def begin(self, key, title, lead=None, *, cover=False):
        self.n += 1
        self.pdf.bookmarkPage(key)
        self.pdf.addOutlineEntry(title, key, level=0)
        self.label('Canary / Guia de iniciantes', LEFT, H - 43, face=BOLD, size=9, color=FOREST)
        self.pdf.setFont(SANS, 9)
        self.pdf.setFillColor(GRAY)
        self.pdf.drawRightString(W - LEFT, H - 43, '15.25  •  Edição para imprimir')
        self.line(LEFT, H - 53, W - LEFT)
        self.y = H - 79
        if not cover:
            self.paragraph(title, face=TITLE, size=29, leading=35, color=INK, after=10)
            self.paragraph(lead, size=11.6, leading=17.2, color=GRAY, after=20)

    def paragraph(self, value, *, x=LEFT, width=BODY, face=SANS, size=10.8, leading=16.1,
                  color=INK, after=9):
        style = ParagraphStyle('text', fontName=face, fontSize=size, leading=leading, textColor=color)
        part = Paragraph(value, style)
        _, height = part.wrap(width, 900)
        if self.y - height < 61:
            raise ValueError(f'Page {self.n} overflow at {self.y:.1f}: {value[:60]}')
        part.drawOn(self.pdf, x, self.y - height)
        self.y -= height + after

    def heading(self, title):
        self.y -= 3
        self.paragraph(title, face=TITLE, size=15.6, leading=20, color=FOREST, after=6)

    def steps(self, rows):
        for number, (title, value) in enumerate(rows, start=1):
            y = self.y
            self.pdf.setFillColor(FOREST)
            self.pdf.circle(LEFT + 10, y - 10, 9, fill=1, stroke=0)
            self.label(str(number), LEFT + 7, y - 13.2, face=BOLD, size=9, color=white)
            self.paragraph(f'<b>{title}.</b> {value}', x=LEFT + 29, width=BODY - 29)

    def note(self, title, value, *, warm=False):
        x = LEFT + 13
        width = BODY - 26
        style = ParagraphStyle('note', fontName=SANS, fontSize=10.4, leading=14.8, textColor=INK)
        part = Paragraph(f'<b>{title}.</b> {value}', style)
        _, height = part.wrap(width, 900)
        lower = self.y - height - 21
        if lower < 61:
            raise ValueError(f'Page {self.n} note overflow: {title}')
        self.pdf.setFillColor(PARCHMENT if warm else PALE)
        self.pdf.rect(LEFT, lower, BODY, height + 21, fill=1, stroke=0)
        self.pdf.setFillColor(GOLD if warm else FOREST)
        self.pdf.rect(LEFT, lower, 2.7, height + 21, fill=1, stroke=0)
        part.drawOn(self.pdf, x, lower + 10)
        self.y = lower - 13

    def native_frame(self, sequence, x, y, width, height):
        asset = GUIDE / sequence['src']
        artwork = ImageReader(str(asset))
        image_width, image_height = artwork.getSize()
        cell_width, cell_height = sequence['width'], sequence['height']
        row, column = divmod(sequence.get('poster', 0), sequence['columns'])
        cell_left = column * cell_width
        cell_top = row * cell_height
        cell_bottom = (row + 1) * cell_height
        # Use the alpha channel to frame the visible pixels without resampling the artwork.
        with Image.open(asset) as strip:
            alpha = strip.convert('RGBA').getchannel('A')
            bounds = alpha.crop((cell_left, cell_top, cell_left + cell_width, cell_bottom)).getbbox()
        inner_left, inner_top, inner_right, inner_bottom = bounds or (0, 0, cell_width, cell_height)
        content_width = inner_right - inner_left
        content_height = inner_bottom - inner_top
        scale = min(width / content_width, height / content_height)
        drawn_width = content_width * scale
        drawn_height = content_height * scale
        left = x + (width - drawn_width) / 2
        bottom = y + (height - drawn_height) / 2

        self.pdf.saveState()
        window = self.pdf.beginPath()
        window.rect(left, bottom, drawn_width, drawn_height)
        self.pdf.clipPath(window, stroke=0)
        self.pdf.drawImage(artwork, left - (cell_left + inner_left) * scale,
                           bottom - (image_height - cell_top - inner_bottom) * scale,
                           width=image_width * scale, height=image_height * scale, mask='auto')
        self.pdf.restoreState()

    def spell_examples(self, spells):
        examples = (('exura', 'effect'), ('exori con', 'missile'),
                    ('exevo frigo hur', 'effect'), ('exori infir nia', 'effect'))
        gap = 9
        card_width = (BODY - gap * (len(examples) - 1)) / len(examples)
        bottom = self.y - 75
        for slot, (words, kind) in enumerate(examples):
            spell = spells[words]
            frames = spell['sequences']
            sequence = next((frame for frame in frames if frame['kind'] == kind), frames[0])
            x = LEFT + slot * (card_width + gap)
            self.pdf.setFillColor(PALE)
            self.pdf.rect(x, bottom, card_width, 75, fill=1, stroke=0)
            self.native_frame(sequence, x + 5, bottom + 18, card_width - 10, 53)
            self.pdf.setFont(MONO, 9.4)
            self.pdf.setFillColor(FOREST)
            self.pdf.drawCentredString(x + card_width / 2, bottom + 5, words)
        self.y = bottom - 9

    def row(self, label, value, *, label_width=141, portrait=None):
        top = self.y
        label_x = LEFT
        if portrait is not None:
            self.native_frame(portrait, LEFT, top - 33, 54, 32)
            label_x += 61
        self.label(label, label_x, top - 11, face=BOLD, size=10, color=FOREST)
        self.paragraph(value, x=LEFT + label_width, width=BODY - label_width,
                       size=10.35, leading=14.9, after=7)
        self.line(LEFT, self.y + 2, W - LEFT)
        self.y -= 5

    def footnote(self, value):
        self.paragraph(value, size=8.5, leading=12, color=GRAY, after=0)

    def end(self):
        self.line(LEFT, 49, W - LEFT)
        self.label('Guia de campo  /  Canary 15.25', LEFT, 34, size=8.6, color=GRAY)
        if self.n > 1:
            x = W - LEFT - 89
            self.label('Voltar ao índice', x, 34, size=8.6, color=FOREST)
            self.pdf.linkRect('', 'indice', (x - 2, 30, x + 65, 45), relative=0, thickness=0)
        self.pdf.setFont(BOLD, 9)
        self.pdf.setFillColor(INK)
        self.pdf.drawRightString(W - LEFT, 34, f'{self.n} / {len(CHAPTERS) + 2}')
        self.pdf.showPage()

    def crop_thais(self):
        bounds = (32224, 32222, 32591, 32347)
        relative = (bounds[0] - 31744, bounds[1] - 30976,
                    bounds[2] - 31744, bounds[3] - 30976)
        with Image.open(MAP) as original:
            region = original.convert('RGB').crop(relative)
        region = ImageEnhance.Brightness(region).enhance(0.92)
        map_width = BODY
        map_height = 169
        bottom = self.y - map_height
        if bottom < 61:
            raise ValueError(f'Page {self.n} map overflow')
        self.pdf.drawImage(ImageReader(region), LEFT, bottom, width=map_width,
                           height=map_height, preserveAspectRatio=False)
        for x, y, tag in ((32369, 32241, 'Templo'), (32428, 32314, 'Entrada da caverna')):
            px = LEFT + (x - bounds[0]) * map_width / (bounds[2] - bounds[0])
            py = bottom + (bounds[3] - y) * map_height / (bounds[3] - bounds[1])
            self.pdf.setFillColor(PARCHMENT)
            self.pdf.setStrokeColor(INK)
            self.pdf.setLineWidth(1.2)
            self.pdf.circle(px, py, 4.5, fill=1, stroke=1)
            label_width = pdfmetrics.stringWidth(tag, BOLD, 9.4) + 13
            self.pdf.roundRect(px + 7, py - 7, label_width, 15, 3, fill=1, stroke=1)
            self.label(tag, px + 13, py - 3.1, face=BOLD, size=9.4)
        self.y = bottom - 7
        self.footnote('Thais, superfície (z 7). Recorte do minimapa que acompanha o Canary. '
                      'Dados cartográficos de TibiaMaps.io, pacote tibia-map-data (MIT).')
        self.y -= 13


def cover(guide):
    guide.begin('indice', 'Guia de iniciantes', cover=True)
    if COVER.is_file():
        with Image.open(COVER) as original:
            size = min(original.width, original.height)
            left = (original.width - size) // 2
            region = original.convert('RGB').crop((left, 0, left + size, size))
            region.thumbnail((300, 300))
            region = ImageEnhance.Color(region).enhance(0.62)
            region = Image.blend(region, Image.new('RGB', region.size, '#f6f5ed'), 0.39)
        guide.pdf.drawImage(ImageReader(region), W - LEFT - 128, guide.y - 123,
                            width=123, height=123)
    guide.paragraph('Guia de<br/>iniciantes', face=TITLE, size=60, leading=61, after=15)
    guide.paragraph('Seus primeiros passos, da cidade à primeira caçada.', size=16, leading=22,
                    color=GRAY, after=19)
    guide.note('Para a primeira sessão', 'Entre com seu personagem, separe uma tecla para a cura '
               'e escolha uma caçada perto da cidade. Volte com recursos sobrando, guarde o loot '
               'no depósito e anote o que precisa levar para a próxima saída.')
    guide.heading('O que você quer fazer agora?')
    for n, (key, title, hint) in enumerate(CHAPTERS, start=2):
        top = guide.y
        guide.label(f'{n:02d}', LEFT + 1, top - 17, face=BOLD, size=11, color=GOLD)
        guide.label(title, LEFT + 33, top - 14.5, face=BOLD, size=12)
        guide.label(hint, LEFT + 33, top - 29, size=9.5, color=GRAY)
        guide.line(LEFT, top - 34, W - LEFT)
        guide.pdf.linkRect('', key, (LEFT, top - 34, W - LEFT, top), relative=0, thickness=0)
        guide.y -= 36
    guide.y -= 10
    guide.footnote('Para usar o mapa por andar, filtrar o catálogo de caças ou assistir aos vídeos, '
                   'abra <b>index.html</b> na mesma pasta deste PDF.')
    guide.end()


def first_steps(guide):
    key, title, _ = CHAPTERS[0]
    guide.begin(key, title, 'Separe os primeiros minutos para aprender a andar, curar e voltar em segurança.')
    guide.heading('Conectar pelo OTClient')
    guide.steps((
        ('Prepare o cliente', 'Abra o OTClient Redemption 4.2 com os assets compatíveis. '
         'No seletor de protocolo use <b>1525</b> e marque <b>HTTP login</b>.'),
        ('Informe a entrada do servidor', 'Use o endereço completo dado pelo operador. '
         f'No WSL deste projeto, quando estiver na máquina do servidor, use {command("http://127.0.0.1:8080/login.php")}. '
         f'O Compose padrão usa {command("http://127.0.0.1:8088/login")}. '
         'Entre com sua conta normal e selecione o personagem.'),
    ))
    guide.note('Se escolheu Monk no MyAAC', 'Você começa no nível 8, no templo de Dawnport. '
               'Siga a rota para Blue Valley no capítulo de vocações e prepare uma cura.', warm=True)
    guide.heading('Dawnport nas quatro vocações clássicas')
    guide.steps((
        ('Conheça Inigo', f'Aproxime-se, diga {command("hi")} e depois {command("play")}, '
         f'{command("hints")} ou {command("vocations")}. Teste as saídas das quatro vocações '
         'clássicas e enfrente um monstro de cada vez.'),
        ('Escolha ao nível 8', 'Fale com Oressa no templo. Para Knight, '
         f'use {command("hi")} › {command("choosing")} › {command("close")} › {command("yes")}. '
         f'Para Paladin, Druid ou Sorcerer, use {command("hi")} › {command("decided")}, '
         'diga a vocação e confirme com <b>yes</b>.'),
        ('Viaje para a cidade', 'Passe pela porta da vocação, abra o baú e fale com o Captain Dreadnought. '
         f'Diga {command("hi")} › {command("passage")} › {command("Thais")} ou {command("Venore")} '
         f'→ {command("yes")}. Se já nasceu no continente, comece pelos preparativos abaixo.'),
    ))
    guide.heading('Monte sua rotina na cidade')
    guide.row('Andar e lutar', 'Use as setas ou clique em um local acessível. Na Battle List, selecione '
              'um alvo para atacar. Evite correr para o meio de vários monstros.')
    guide.row('Curar e conversar', 'Associe a cura ou poção a uma tecla da barra de ações. Perto de um NPC, '
              f'comece com {command("hi")} e use {command("trade")} quando quiser negociar.')
    guide.row('Preparar e voltar', 'Marque templo e depósito. Leve poções, comida, corda e pá. '
              'Reserve capacidade na mochila para o loot e volte antes de gastar toda a cura.')
    guide.footnote('Consulte o ' + source('guia do cliente', 'deployment/client/README.md') + ' para a conexão.')
    guide.end()


def vocations(guide):
    key, title, _ = CHAPTERS[1]
    guide.begin(key, title, 'Escolha o tipo de combate que você quer praticar nas primeiras caças. '
                'Teste a cura e uma habilidade em um local seguro antes de sair.')
    guide.row('Knight · linha de frente', 'Treine o tipo da sua arma (espada, machado ou clava). '
              'Comece com um alvo de cada vez antes de proteger uma party.')
    guide.row('Paladin · distância', 'Use lança, arco ou besta conforme o equipamento. Treine distância '
              'e confira a munição. Mantenha espaço para se mover sem atrair outro grupo de criaturas.')
    guide.row('Druid · cura e dano', 'Pratique uma cura própria e um ataque elemental. Em party, '
              'confira o alvo ao curar um aliado.')
    guide.row('Sorcerer · dano mágico', 'Comece com um ataque de alvo único. Teste a reação dos monstros '
              'aos elementos e reserve mana para curar. Treine nível mágico com uso regular de mana.')
    guide.row('Monk · punhos e ritmo', 'Combate corpo a corpo com habilidade de punho. Gere Harmony '
              'com um jab antes de usar Tiger Clash. Escolha uma cura própria para a saída.')
    guide.heading('Do MyAAC a Blue Valley como Monk')
    guide.steps((
        ('Crie Monk', 'Escolha <b>Monk</b> em <b>Character Vocation</b>. Você começa no nível 8, '
         'no templo de Dawnport (32064, 31894, piso 6).'),
        ('Encontre Manop', 'Ande poucos passos a oeste até <b>Ambassador Manop</b> '
         '(32061, 31894, piso 6). Diga ' + command('hi') + ' › ' + command('invitation') + ' › '
         + command('yes') + '.'),
        ('Use um santuário', 'Suba pela escadaria norte do salão (32063, 31890, piso 6). '
         'No piso 5, ande 4 passos a oeste, 1 ao sul, 2 a oeste e 1 ao sul (32057, 31890). '
         'Continue a oeste e desça na saída '
         '(32051, 31890, piso 5). Clique com o botão direito de perto '
         'no santuário oeste (32048, 31888, piso 6). Volte pelas mesmas escadas e diga a Manop '
         + command('hi') + ' › ' + command('seeker') + ' › ' + command('yes') + '.'),
        ('Chegue a Blue Valley', 'Você aparece no templo (33614, 31494, piso 7) e passa a ter Thais '
         'como cidade natal. Peça ' + command('spells') + ' a <b>Enpa Rudra</b> e '
         + command('pilgrimage') + ' a <b>Enpa-Deia Pema</b>.'),
    ))
    guide.paragraph('A partir do nível 20, leve 20.000 gp para a promoção. Em Blue Valley, Monk fala com '
                    'Enpa Rudra (' + command('hi') + ' › ' + command('promote') + ' › ' + command('yes')
                    + '). Em Thais, use ' + command('hail king') + ' › ' + command('promotion') + ' › '
                    + command('yes') + ' com King Tibianus.')
    guide.note('Primeiro atalho', 'Abra <b>Spell List</b> com Alt+L e use <b>Assign Spell</b> e '
               '<b>Assign Hotkey</b> na barra de ações. No WSL deste projeto, as magias iniciais de Monk '
               'podem ser usadas diretamente. Quando o jogo exigir aprendizado, diga ' + command('hi')
               + ', peça ' + command('spells') + ' e diga o nome da magia ao treinador.')
    guide.footnote('Veja os marcos da rota no mapa do HTML. Consulte as '
                   + source('vocações', 'data/XML/vocations.xml') + ' e os diálogos de '
                   + source('Manop', 'data-otservbr-global/npc/ambassador_manop.lua') + ' e '
                   + source('Rudra', 'data-otservbr-global/npc/enpa_rudra.lua') + '.')
    guide.end()


def starter_spells(guide):
    key, title, _ = CHAPTERS[2]
    guide.begin(key, title, 'Esta seleção usa o nível mínimo e a mana por conjuração do Canary. '
                'A marca P sinaliza que a magia pede Premium.')
    if guide.with_client_assets:
        guide.spell_examples(native_frames('native-spells.js', 'canaryGuideNativeSpells'))
    guide.heading('Cura própria para colocar na barra')
    guide.row('Knight', command('exura infir ico') + ' (nível 1, 10 mana) · '
              + command('exura ico') + ' (8, 40).')
    guide.row('Outras quatro vocações', command('exura infir') + ' (nível 1, 6 mana) · '
              + command('exura') + ' (8, 20). Paladin pode usar ' + command('exura san') + ' (35, 160).')
    guide.heading('Ataques e suporte por vocação')
    guide.row('Knight', command('exori ico') + ' (16, 30), golpe com alvo · '
              + command('exori') + ' (35, 115, P), golpe ao redor do personagem.')
    guide.row('Paladin', command('exori con') + ' (23, 25, P), lança etérea com alvo · '
              + command('exori san') + ' (40, 20, P), dano sagrado.')
    guide.row('Druid', command('exori tera') + ' (13, 20), dano de terra · '
              + command('exevo frigo hur') + ' (18, 25), onda de gelo na direção escolhida · '
              + command('exura sio "Nome"') + ' (18, 120, P), cura de aliado.')
    guide.row('Sorcerer', command('exori infir vis') + ' (1, 6), energia leve · '
              + command('exori vis') + ' (12, 20, P), energia · '
              + command('exevo flam hur') + ' (18, 25, P), onda de fogo na direção escolhida.')
    guide.row('Monk', command('exori infir pug') + ' (0, 3), gera Harmony · '
              + command('exori infir nia') + ' (0, 3), gasta Harmony · '
              + command('exori pug') + ' (14, 30), gera Harmony · '
              + command('exura tio sio "Nome"') + ' (18, 120, P), cura de aliado.')
    guide.heading('Utilidade para as cinco vocações')
    guide.paragraph(command('utevo lux') + ' (8, 20) ilumina. ' + command('exana pox') + ' (10, 30) '
                    'cura veneno. ' + command('exani tera') + ' (9, 20, P) sobe em um ponto de corda. '
                    + command('utani hur') + ' (14, 60, P) acelera o movimento.')
    guide.note('Quando falhar', 'Espere a recarga, confira a mana e leia a mensagem do jogo. '
               'Para ' + command('exura sio "Nome"') + ', substitua Nome pelo personagem e mantenha '
               'as aspas. Leve corda física mesmo usando a magia de corda.', warm=True)
    guide.footnote('Explore os esquemas de posicionamento no HTML. '
                   'Consulte as ' + source('magias do servidor', 'data/scripts/spells/') + '.')
    guide.end()


def hunts(guide):
    key, title, _ = CHAPTERS[3]
    guide.begin(key, title, 'Uma boa caça inicial tem monstros que você aguenta sozinho e um caminho de volta que você reconhece.')
    guide.steps((
        ('Filtre pela sua cidade', 'No HTML, abra <b>Explorar caças</b>. Procure por cidade, monstro ou nome '
         'da trilha e use a faixa de nível para reduzir opções. Nível e vocação do catálogo são metadados '
         'do motor de bots. Valide pessoalmente dificuldade, acesso e equipamento.'),
        ('Leia a rota inteira', '<b>Ida</b> aproxima você da área, <b>patrulha</b> marca pontos da caça '
         'e <b>volta</b> indica o retorno quando registrado. A trilha pode começar fora do depósito. '
         'A ligação entre dois pontos indica sequência da rota, com possíveis obstáculos no meio.'),
        ('Anote a primeira mudança de andar', 'No minimapa, z 7 é a referência da superfície, z 8 fica '
         'abaixo e z 6 fica acima. Se entrar com uma pá, confira se há uma corda para voltar. '
         'Dê uma volta curta antes de aprofundar a exploração.'),
    ))
    guide.crop_thais()
    guide.heading('Duas trilhas para abrir no catálogo')
    guide.row('Wasp Cave • Thais', 'Rota 77, marcada para Paladin no motor. Entre com pá em '
              '<b>(32428, 32314, 7)</b> e procure a saída com corda no mesmo x/y em z 8. '
              'Compare o trecho com o recorte acima.')
    guide.row('Swamp Trolls • Venore', 'Rota 65, começa perto do depósito em '
              '<b>(33019, 32053, 6)</b>. Um ponto inicial da caça fica em <b>(32935, 32137, 6)</b>. '
              'A trilha passa por escada e ponto de corda.')
    guide.note('Se a rota travar', 'Pare em solo seguro, confira o andar e procure a entrada de volta no '
               'minimapa. Se faltar acesso, escolha outra caça perto do depósito.', warm=True)
    guide.end()


def bestiary(guide):
    key, title, _ = CHAPTERS[4]
    guide.begin(key, title, 'Confira o que a criatura faz antes de ir atrás do XP. Os valores abaixo '
                'são a vida e a experiência base dos monstros do datapack.')
    guide.heading('Sete criaturas das primeiras rotas')
    sprites = native_frames('native-monsters.js', 'canaryGuideNativeMonsters') if guide.with_client_assets else {}

    def portrait(name):
        return sprites[name]['sequences'][0] if sprites else None

    guide.row('Mountain Troll', '<b>Dawnport · rota 8 · 30 HP / 12 XP.</b> Ataca corpo a corpo. '
              'Recebe 15% a mais de dano físico. Puxe um por vez e recue pelo trecho que já conhece.',
              portrait=portrait('Mountain Troll'))
    guide.row('Wasp', '<b>Thais · rota 77 · 35 HP / 24 XP.</b> Aplica veneno no contato. '
              'O dano de terra é bloqueado. Separe a cura de veneno antes de descer.',
              portrait=portrait('Wasp'))
    guide.row('Swamp Troll', '<b>Venore · rota 65 · 55 HP / 25 XP.</b> O ataque corpo a corpo pode envenenar. '
              'Evite reunir vários no corredor. Resiste 15% ao dano de terra.',
              portrait=portrait('Swamp Troll'))
    guide.row('Rotworm', '<b>Venore · rotas 60 e 65 · 65 HP / 40 XP.</b> Ataca de perto. '
              'Comece perto da saída e enfrente um por vez.', portrait=portrait('Rotworm'))
    guide.row('Carrion Worm', '<b>Venore · rota 60 · 145 HP / 70 XP.</b> Mais resistente que Rotworm. '
              'Isole antes de lutar. Recebe 5% a mais de dano de fogo e de gelo.',
              portrait=portrait('Carrion Worm'))
    guide.row('Marsh Stalker', '<b>Venore · rota 65 · 100 HP / 50 XP.</b> Combina corpo a corpo e uma '
              'explosão física à distância. Evite ficar agrupado. Recebe 5% a mais de dano de terra.',
              portrait=portrait('Marsh Stalker'))
    guide.row('Swampling', '<b>Venore · rota 65 · 80 HP / 45 XP.</b> Causa dano de terra à distância '
              'e pode reduzir sua velocidade. Saia da frente do monstro e preserve espaço para voltar.',
              portrait=portrait('Swampling'))
    guide.heading('Como ler os ataques')
    guide.paragraph('<b>Corpo a corpo</b> exige proximidade. <b>À distância</b> pode alcançar você '
                    'enquanto recua. <b>Em área</b> pode atingir companheiros próximos ou a linha '
                    'à frente da criatura. <b>Condições</b> como veneno e lentidão podem continuar '
                    'afetando a saída. Planeje a cura, o espaço e o caminho de volta.')
    guide.note('Progresso no cliente', 'Consulte a entrada da criatura na Cyclopedia e acompanhe '
               'seus abates. No HTML, use o bestiário para cruzar os alvos com as rotas de caça. '
               'A lista da rota registra os alvos previstos. Confira os monstros que estão no local.', warm=True)
    guide.footnote('Consulte os ' + source('monstros do datapack', 'data-otservbr-global/monster/')
                   + ' e os ' + source('alvos das caças', 'data/bot/authored/hunt_targets.csv') + '.')
    guide.end()


def brain(guide):
    key, title, _ = CHAPTERS[5]
    guide.begin(key, title, 'O Brain é um companheiro opcional. Ele pode ajudar a escolher uma caça, acompanhar '
                'o grupo ou buscar poções quando houver uma ação disponível.')
    guide.steps((
        ('Encontre um companheiro habilitado', 'Confirme com o operador quais personagens usam Brain. '
         'Você pode convidar um bot visível pelo menu <b>Invite to Party</b>. '
         f'{command("/party ek,ed")} pede Knight e Druid ao motor, sujeito à disponibilidade. '
         'O comando de grupo por vocação pode selecionar bots comuns.'),
        ('Peça uma coisa de cada vez', f'No chat, digite {command("/brain")} para ver a ajuda. '
         f'Use {command("/brain &lt;pedido&gt;")} ou envie uma mensagem privada ao personagem pelo nome completo. '
         'Use o comando também no canal da party. Na conversa local, fique perto de um bot da mesma party.'),
        ('Lidere e acompanhe', 'O líder humano define objetivos do grupo. Membros podem conversar e '
         'sugerir. Ao aceitar uma rota guiada, siga o bot no mesmo andar, mantendo até seis casas de distância. '
         'Se ele parar em uma escada, acompanhe a mudança de piso e retome o contato.'),
    ))
    guide.heading('Pedidos para a sua primeira sessão')
    guide.row('Acompanhar', command('/brain siga comigo'))
    guide.row('Esperar', command('/brain fique aqui por um momento'))
    guide.row('Buscar poções', command('/brain vamos comprar poções antes da próxima hunt'))
    guide.row('Planejar outra caça', command('/brain planeje uma hunt diferente, adequada à nossa party'))
    guide.note('Confira o que aconteceu', 'Uma resposta indica uma proposta. Veja no jogo se o bot '
               'terminou o trajeto, entrou em combate ou voltou da compra. Rota, loja, saldo, capacidade '
               'ou disponibilidade podem impedir a ação. Refaça o pedido quando o grupo estiver pronto.')
    guide.footnote('Para dispensar os bots do grupo use ' + command('/party leave') + '. '
                   'Consulte o ' + source('guia do Brain', 'deployment/brain/README.md#playing') + ' para mais detalhes.')
    guide.end()


def market(guide):
    key, title, _ = CHAPTERS[6]
    guide.begin(key, title, 'O Market fica no depósito. Abra o locker e procure o compartimento Market. '
                'Confira sempre o item, a quantidade e o preço por unidade.')
    guide.heading('Comprar ou vender na hora')
    guide.steps((
        ('Comprar de um anúncio', 'Pesquise o item em <b>Sell Offers</b>, compare o preço por unidade, '
         'selecione a quantidade e use <b>Accept</b>. Abra a <b>Inbox</b> para retirar os itens comprados.'),
        ('Vender para um comprador', 'Deixe o item negociável no depósito da cidade e consulte '
         '<b>Buy Offers</b>. Aceite apenas a quantidade desejada. O ouro recebido entra no banco.'),
    ))
    guide.heading('Criar e acompanhar uma oferta')
    guide.steps((
        ('Escolha o lado', 'Em <b>Create Offer</b>, selecione <b>Buy</b> para procurar um item ou '
         '<b>Sell</b> para anunciar o que você tem. Preencha <b>Piece Price</b> e a quantidade.'),
        ('Revise o total e a taxa', 'Confira <b>Fee</b> e verifique seu saldo bancário. '
         'A configuração padrão exige Premium para criar ofertas. Jogadores free podem aceitar ofertas existentes.'),
        ('Volte à lista de ofertas', 'Acompanhe <b>My Offers</b> › <b>Current Offers</b>. '
         'Use <b>Cancel Offer</b> para o restante de uma oferta aberta. Confira a Inbox para itens e o banco para valor reservado.'),
    ))
    guide.note('Treine com uma unidade', 'Se três itens custam 120 gold cada, o subtotal é 360 gold. '
               'A taxa exibida ao criar a oferta entra à parte. Negocie uma unidade barata na sua primeira '
               'operação para aprender onde o item e o dinheiro aparecem.')
    guide.heading('O que esperar das ofertas dos bots')
    guide.paragraph('Os bots abastecem o livro periodicamente. A chance de comprar de você depende de '
                    'preço, estoque e seleção do agendador. Comece comparando ofertas já abertas. '
                    'Uma venda pode ocorrer em partes e o tempo até a negociação varia.')
    guide.note('Coloque ouro no banco', 'Em Thais, procure Naji na área do depósito. '
               f'Diga {command("hi")} › {command("deposit all")} › {command("yes")} para depositar o ouro '
               f'que está com você. Use {command("balance")} para conferir o saldo.')
    guide.footnote('Consulte a ' + source('configuração do Market', 'config.lua.dist') + ' e o '
                   + source('agendador dos bots', 'data/scripts/globalevents/bot_market.lua') + '.')
    guide.end()


def houses(guide):
    key, title, _ = CHAPTERS[7]
    guide.begin(key, title, 'Confira o nome na porta e decida se você quer ser proprietário ou apenas '
                'ter acesso. Veja também as regras de aluguel do seu servidor.')
    guide.heading('Casa comum')
    guide.steps((
        ('Procure um leilão', 'Na <b>Cyclopedia</b>, abra <b>Houses</b>, selecione a cidade e '
         'examine as casas em leilão. O servidor verifica vocação, Premium, um lance ativo por conta '
         'e saldo para o teto do lance mais o aluguel nominal. Confira os valores antes de usar <b>Bid</b>.'),
        ('Se o servidor vende pela porta', f'Use {command("!buyhouse")} de frente para a porta de uma casa '
         'vaga, no tile de entrada. Essa opção requer Premium e obedece ao nível mínimo configurado '
         'pelo servidor. O comando fica desativado quando o servidor usa o leilão da Cyclopedia.'),
    ))
    guide.heading('Casa que pertence a um bot')
    guide.row('Assumir como dono', command('/house "Nome exato" owner') + '<br/>Tenha no banco ao menos o '
              'valor nominal do aluguel e esteja sem casa própria. A mobília anterior é retirada na transferência.')
    guide.row('Ter acesso', command('/house "Nome exato" sub-owner') + '<br/>Você recebe permissão de '
              'subdono. O bot continua proprietário e esse comando não cobra ouro.')
    guide.row('Liberar a casa', command('/house "Nome exato" release') + '<br/>Só o dono atual pode '
              'liberar. O agendador pode devolver a casa e a mobília original ao bot depois.')
    guide.note('Antes de entregar', 'Retire o que você quer guardar, mova para o depósito e confira quem '
               'ainda tem acesso. Use aspas retas com o nome exatamente como aparece no jogo. '
               'O WSL padrão deste projeto desliga cobrança periódica, mas o comando <b>owner</b> '
               'continua conferindo seu saldo bancário.', warm=True)
    guide.paragraph('Se o servidor permitir, use ' + command('aleta sio') + ' para editar visitantes, '
                    + command('aleta som') + ' para editar subdonos e ' + command('aleta grav')
                    + ' de frente para uma porta para editar o acesso a ela.')
    guide.footnote('Consulte os ' + source('comandos de casas de bots', 'data/scripts/talkactions/player/bot_house.lua')
                   + ' e a ' + source('configuração WSL', 'deployment/wsl/game-entrypoint.py') + '.')
    guide.end()


def map_and_cast(guide):
    key, title, _ = CHAPTERS[8]
    guide.begin(key, title, 'Use o mapa para se orientar, o catálogo para planejar um trajeto e o cast '
                'para observar o jogo pela câmera de outro personagem.')
    guide.heading('Minimapa no jogo')
    guide.paragraph('No centro de Thais, fale com <b>Guide Luke</b> usando ' + command('hi') + ', '
                    + command('map') + ' e ' + command('yes') + '. Ele marca serviços da cidade no minimapa. '
                    'Localize depósito, banco e lojas antes da primeira saída. Se a rota muda de andar, '
                    'compare também o z da coordenada.')
    guide.heading('Mapa no guia e World Map')
    guide.row('Mapa do guia', 'Na edição interativa, escolha a caça, passe pelos pisos com a trilha e consulte '
              'os pontos de ida, patrulha e volta sobre a cartografia. Funciona com a cópia local do guia.')
    guide.row('World Map do servidor', 'Quando o operador habilita a página, ela mostra as posições '
              'salvas de bots e permite trocar o piso. No WSL local, abra '
              + command('http://127.0.0.1:8080/index.php/worldmap') + '.')
    guide.heading('Assistir a um personagem ao vivo')
    guide.steps((
        ('Use a entrada MyAAC com cast', 'Selecione protocolo 1525 e use o endereço compatível com cast. '
         f'No WSL local ele é {command("http://127.0.0.1:8080/login.php")}.'),
        ('Escolha o tipo de transmissão', f'Use {command("@cast")} para bots, ou {command("@livestream")} '
         'para jogadores que iniciaram transmissão. Deixe o campo de senha vazio e escolha um nome na lista.'),
        ('Aprenda com uma volta curta', 'Observe como o personagem desce, cura ou volta para o depósito. '
         f'Para transmitir seu próprio personagem, use {command("!livestream on")} se o recurso estiver habilitado.'),
    ))
    guide.note('Quando o endereço é remoto', 'Endereços 127.0.0.1 só funcionam no próprio computador '
               'que hospeda o servidor. Use o endereço do jogo, do cast e do site que o operador forneceu.')
    guide.end()


def reference(guide):
    key, title, _ = CHAPTERS[9]
    guide.begin(key, title, 'Se algo sair do esperado, use a mensagem do jogo e confirme os pré-requisitos do fluxo.')
    guide.row('Conexão recusada', 'Confira protocolo 1525, assets 15.25, HTTP login e endereço completo. '
              'Verifique com o operador o endereço anunciado na lista de personagens.')
    guide.row('Sem rota de volta', 'Confira o z e volte ao último ponto conhecido. Buracos podem exigir '
              'corda na saída. Guarde poções para voltar em segurança.')
    guide.row('O bot não age', 'Confirme se é um companheiro Brain, quem lidera a party, se estão no mesmo '
              'andar e se o grupo terminou de se reunir. Faça um pedido curto de cada vez.')
    guide.row('O mercado não mostra loot', 'Confirme se o item é negociável e está no depósito da cidade '
              'atual. Veja se você pesquisou o lado correto do livro ou se a oferta já saiu da lista.')
    guide.row('O comando de casa falhou', 'Copie o nome pela porta, confirme quem é o dono e veja o saldo '
              'bancário. No leilão, siga os requisitos da Cyclopedia.')
    guide.heading('Palavras que aparecem no jogo')
    guide.paragraph('<b>Hunt</b> é uma caçada. <b>Loot</b> são itens obtidos. '
                    '<b>Depot</b> é o depósito da cidade. <b>Inbox</b> recebe itens. '
                    '<b>Party</b> é o grupo. <b>Cast</b> abre uma câmera de espectador. '
                    '<b>z</b> indica o andar. <b>EK, ED, RP e MS</b> são abreviações usadas para '
                    'Knight, Druid, Paladin e Sorcerer.')
    guide.note('No próximo login', 'Escolha uma caça perto de onde você está, leve ferramentas e '
               'faça uma ida curta. Na volta, guarde o loot, compare os preços e veja qual parte da rota '
               'vale repetir acompanhado.')
    guide.footnote('Veja mapa, catálogo e tutoriais em vídeo no <b>index.html</b> da mesma pasta. '
                   'Consulte o ' + source('Canary com bots e cast', 'README.md') + ', os '
                   + source('dados de caça', 'data/bot/authored/hunt_scripts.csv') + ' e o '
                   + source('guia do cliente', 'deployment/client/README.md') + '.')
    guide.end()


def credits(guide):
    guide.begin('creditos', 'Créditos de imagem', 'A capa é uma ilustração gerada para este guia. '
                'O recorte de Thais vem do andar 7 do minimapa do TibiaMaps.')
    guide.heading('Cartografia do TibiaMaps')
    guide.paragraph('<link href="https://github.com/tibiamaps/tibia-map-data" color="#2b5647">'
                    'github.com/tibiamaps/tibia-map-data</link> · Licença MIT')
    license_file = REPO / 'deployment/web/voxel-explorer/public/data/LICENSE-map.txt'
    for paragraph in license_file.read_text(encoding='utf-8').strip().split('\n\n'):
        guide.paragraph(escape(' '.join(paragraph.splitlines())), size=10, leading=14)
    guide.end()


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('--with-client-assets', action='store_true', help='Build the local edition with installed client frames')
    args = parser.parse_args()
    output = GUIDE / ('guia-de-iniciantes.pdf' if args.with_client_assets else 'guia-de-iniciantes-publico.pdf')
    guide = Guide(output, args.with_client_assets)
    for page in (cover, first_steps, vocations, starter_spells, hunts, bestiary,
                 brain, market, houses, map_and_cast, reference, credits):
        page(guide)
    guide.pdf.save()
    print(output)


if __name__ == '__main__':
    main()
