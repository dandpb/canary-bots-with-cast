"""Render the original guide clips. Requires Pillow and imageio-ffmpeg."""

import argparse
from array import array
from dataclasses import dataclass
from functools import cache
from math import cos, hypot, pi, sin
import os
from pathlib import Path
from random import Random
import re
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import quote
import wave

import imageio_ffmpeg
from PIL import Image, ImageDraw, ImageFont


WIDTH, HEIGHT, FPS = 1280, 720, 24
STEP_FRAMES = 156
PANEL = (610, 128, 1206, 590)
CREAM = '#f5eacb'
MUTED = '#abbeb3'
MINT = '#b7efc1'
GOLD = '#edc37a'
INK = '#102220'
HAIRLINE = '#334942'
FONT_ROOT = Path(os.environ.get('WINDIR', '/usr/share/fonts/truetype/dejavu'))
if os.name == 'nt':
    FONT_ROOT /= 'Fonts'
    FONT_NAMES = {'title': 'georgia.ttf', 'body': 'segoeui.ttf', 'bold': 'segoeuib.ttf', 'mono': 'consola.ttf'}
else:
    FONT_NAMES = {
        'title': 'DejaVuSerif.ttf', 'body': 'DejaVuSans.ttf',
        'bold': 'DejaVuSans-Bold.ttf', 'mono': 'DejaVuSansMono.ttf',
    }


@dataclass(frozen=True)
class Step:
    title: str
    description: str
    panel: str
    anchor: str


@dataclass(frozen=True)
class Clip:
    slug: str
    name: str
    steps: tuple[Step, ...]


CLIPS = (
    Clip('planeje-sua-caca', 'Planeje sua primeira caça', (
        Step('Escolha a caça', 'Filtre por nível e cidade. Para a primeira saída, escolha um lugar perto do seu ponto de retorno.', 'catalog', 'Nível • Cidade • Retorno'),
        Step('Confira o mapa', 'Anote as coordenadas e o andar do primeiro ponto da rota. No jogo, reconheça o caminho de volta.', 'game_map', 'O ponto da rota serve de referência'),
        Step('Teste aos poucos', 'Leve poções e espaço livre. Enfrente poucos monstros e observe o quanto precisa se curar.', 'pack', 'Poções • Espaço • Cura'),
        Step('Volte com margem', 'Quando as poções começarem a acabar, retorne à cidade. Reabasteça antes de tentar uma rota maior.', 'return', 'A reserva é para a volta'),
    )),
    Clip('use-o-brain', 'Jogue com o Brain', (
        Step('Convide o bot', 'Procure um companheiro habilitado para o Brain e convide-o para a party pelo cliente.', 'party', 'Brain depende da configuração do mundo'),
        Step('Peça uma ação', 'Como líder da party, digite um pedido de cada vez. Experimente pedir que o companheiro espere.', 'command', '/brain fique aqui por um momento'),
        Step('Veja se ele aceitou', 'Aguarde a resposta e confira o que o bot faz. A reposição de poções depende da rota, da loja e dos recursos dele.', 'status', 'Uma resposta pode vir antes da ação'),
        Step('Siga em grupo', 'Chegue perto, peça para ele seguir e acompanhe o primeiro trecho. Se houver distância, pare.', 'follow', '/brain siga comigo'),
    )),
)


@cache
def font(role, size):
    return ImageFont.truetype(str(FONT_ROOT / FONT_NAMES[role]), size)


def lines_for(text, width, face):
    lines, line = [], ''
    for word in text.split():
        proposal = f'{line} {word}'.strip()
        if line and face.getlength(proposal) > width:
            lines.append(line)
            line = word
        else:
            line = proposal
    return [*lines, line]


def label(draw, position, text, fill=MUTED, size=17):
    draw.text(position, text, font=font('mono', size), fill=fill, anchor='lt')


def rounded(draw, box, fill, outline=None, radius=16, width=1):
    draw.rounded_rectangle(box, radius, fill, outline, width)


def point(draw, xy, size, fill, outline=None, width=1):
    x, y = xy
    draw.ellipse((x - size, y - size, x + size, y + size), fill, outline, width)


def mix(a, b, t):
    return a + (b - a) * t


def smooth(value):
    value = min(1., max(0., value))
    return value * value * (3 - 2 * value)


@cache
def backdrop():
    rng = Random(65001)
    wash = Image.new('RGB', (256, 144))
    pixels = []
    for y in range(wash.height):
        for x in range(wash.width):
            distance = hypot((x - 198) / 205, (y - 41) / 180)
            light = max(0., 1 - distance) * .68
            grain = rng.choice((-1, 0, 0, 1))
            pixels.append(tuple(round(mix(a, b, light)) + grain for a, b in zip((13, 25, 23), (29, 58, 47))))
    wash.putdata(pixels)
    image = wash.resize((WIDTH, HEIGHT), Image.Resampling.BICUBIC)
    draw = ImageDraw.Draw(image)
    for x in range(54, WIDTH - 26, 24):
        for y in range(21, HEIGHT - 7, 24):
            if x > 550 or y > 578:
                draw.point((x, y), fill='#40594b')
    draw.line((72, 94, 1206, 94), fill=HAIRLINE)
    draw.line((72, 626, 1206, 626), fill=HAIRLINE)
    return image


@cache
def terrain():
    """A schematic landscape drawn for this clip, independent of game assets."""
    width, height = PANEL[2] - PANEL[0] + 1, PANEL[3] - PANEL[1] + 1
    image = Image.new('RGB', (width, height), '#142923')
    draw = ImageDraw.Draw(image)
    rng = Random(905)
    for x in range(22, width, 22):
        for y in range(18, height, 22):
            draw.point((x, y), fill='#4a6252')
    for cx, cy, factor in ((151, 252, 1.22), (436, 95, 1.08), (453, 385, .70)):
        for index, radius in enumerate(range(46, 246, 19)):
            coords = []
            for degree in range(0, 362, 3):
                angle = pi * degree / 180
                warped = radius * (1 + .10 * sin(angle * 3 + index * .19) + .07 * cos(angle * 5 + index * .19))
                coords.append((cx + warped * cos(angle) * factor, cy + warped * sin(angle) * .64))
            draw.line(coords, fill='#385447' if index % 3 else '#4d6856', width=1)
    for _ in range(110):
        x = rng.randrange(width - 10)
        y = rng.randrange(height - 10)
        draw.line((x, y, x + 3, y + 1), fill=rng.choice(('#2c483c', '#30493d', '#3b5547')))
    mask = Image.new('L', image.size)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, width - 1, height - 1), 28, fill=255)
    return image, mask


def compass(draw, x, y):
    point(draw, (x, y), 15, None, GOLD)
    draw.polygon(((x, y - 11), (x + 4, y + 4), (x, y + 2), (x - 4, y + 4)), fill=GOLD)


def section(draw, name, flavor):
    label(draw, (642, 154), name, GOLD)
    label(draw, (642, 184), flavor, MUTED, 15)


def cards(draw, name, flavor, rows, time):
    section(draw, name, flavor)
    for index, (primary, secondary) in enumerate(rows):
        y = 225 + index * 102
        selected = index == 0
        rounded(draw, (642, y, 1173, y + 86), '#263d31' if selected else '#162a26', GOLD if selected else '#355347')
        point(draw, (678, y + 43), 10, GOLD if selected else '#557364')
        draw.text((711, y + 16), primary, font=font('bold', 26), fill=CREAM, anchor='lt')
        label(draw, (712, y + 53), secondary, size=16)
        if selected:
            point(draw, (1134, y + 43), 13 + 3 * sin(time * 4), None, '#8bb594')


@cache
def hunt_example_map():
    repo = Path(__file__).resolve().parents[3]
    floor_file = repo / 'deployment/web/plugins/worldmap/static/floors/floor-06.png'
    # World Map origin and the first Swamp Trolls patrol point in hunt_waypoints/65.csv.
    x, y = 32935 - 31744, 32137 - 30976
    with Image.open(floor_file) as floor:
        crop = floor.crop((x - 132, y - 70, x + 134, y + 67)).convert('RGBA')
    crop = crop.resize((532, 274), Image.Resampling.NEAREST)
    base = Image.new('RGBA', crop.size, '#0d221c')
    base.alpha_composite(crop)
    return base.convert('RGB')


def game_map_scene(image, draw, time):
    section(draw, 'Swamp Trolls · Venore', 'Primeiro ponto de patrulha do catálogo')
    image.paste(hunt_example_map(), (642, 218))
    draw.rectangle((642, 218, 1173, 491), outline='#65846c')
    pin = (906, 358)
    point(draw, pin, 19 + 4 * sin(time * 3), None, CREAM, 2)
    point(draw, pin, 11, INK, GOLD, 2)
    point(draw, pin, 4, GOLD)
    rounded(draw, (654, 453, 891, 483), INK, HAIRLINE, radius=6)
    label(draw, (665, 461), '32935, 32137 · andar 6', CREAM, 17)
    label(draw, (642, 514), 'tibia-map-data / tibiamaps.io (MIT) · World Map do Canary', MUTED, 14)


def route_point(points, t):
    lengths = [hypot(b[0] - a[0], b[1] - a[1]) for a, b in zip(points, points[1:])]
    distance = sum(lengths) * t
    path = [points[0]]
    for a, b, length in zip(points, points[1:], lengths):
        (ax, ay), (bx, by) = a, b
        if distance <= length:
            end = (round(mix(ax, bx, distance / length)), round(mix(ay, by, distance / length)))
            return end, [*path, end]
        path.append(b)
        distance -= length
    return points[-1], path


def return_scene(draw, time):
    section(draw, 'Rota de retorno', 'Esquema ilustrado')
    points = [(1087, 270), (1029, 323), (973, 349), (914, 324), (842, 354), (842, 398), (795, 434), (738, 431), (695, 460)]
    t = smooth((time - .13) / 4.4)
    end, partial = route_point(points, t)
    draw.line(points, fill='#0c1d19', width=13, joint='curve')
    draw.line(points, fill='#65836d', width=4, joint='curve')
    draw.line(partial, fill=GOLD, width=6, joint='curve')
    for xy in (points[0], points[-1]):
        point(draw, xy, 8, INK, CREAM, 2)
    point(draw, end, 11, '#0f1e1b')
    point(draw, end, 6, MINT)
    rounded(draw, (652, 489, 812, 530), INK, HAIRLINE)
    label(draw, (670, 500), 'Cidade', CREAM, 20)
    rounded(draw, (979, 223, 1135, 260), INK, HAIRLINE)
    label(draw, (997, 232), 'Entrada', CREAM, 20)


def supply_scene(draw, time):
    section(draw, 'Prepare a mochila', 'Confira antes de entrar')
    for index, title in enumerate(('Poções', 'Capacidade', 'Saída')):
        x = 642 + index * 182
        rounded(draw, (x, 240, x + 162, 454), '#172a26', HAIRLINE, 18)
        point(draw, (x + 81, 322), 43, '#223c31', '#42664e')
        center = x + 81
        if index == 0:
            rounded(draw, (center - 17, 311, center + 17, 345), GOLD, radius=11)
            rounded(draw, (center - 7, 297, center + 7, 317), CREAM, radius=4)
        elif index == 1:
            rounded(draw, (center - 21, 308, center + 21, 344), MINT, radius=10)
            rounded(draw, (center - 9, 300, center + 9, 314), None, MINT, 6, 3)
            draw.line((center - 12, 329, center + 12, 329), fill=INK, width=3)
        else:
            draw.line((center - 17, 341, center - 17, 302, center + 12, 302, center + 12, 341), fill=GOLD, width=4)
            draw.line((center, 324, center + 25, 324, center + 18, 317), fill=CREAM, width=3)
            draw.line((center + 25, 324, center + 18, 331), fill=CREAM, width=3)
        draw.text((center, 392), title, font=font('bold', 20), fill=CREAM, anchor='mt')
        if time > .40 + index * .58:
            draw.line((center - 7, 429, center - 1, 435, center + 9, 423), MINT, width=3)
    label(draw, (664, 508), 'Pare para conferir a reserva de cura.', CREAM, 20)


def actor(draw, xy, name, fill, offset=31):
    x, y = xy
    point(draw, xy, 27, '#10251f', fill, 2)
    point(draw, (x, y - 5), 6, fill)
    draw.arc((x - 10, y + 1, x + 10, y + 20), 200, 339, fill, 4)
    draw.text((x, y + offset), name, font=font('bold', 23), fill=CREAM, anchor='mt')


def party_scene(draw, time, follow=False):
    section(draw, 'Party com companheiro' if not follow else 'Caminhe com a party', 'Demonstração ilustrada')
    travel = round(132 * smooth((time - .7) / 4.3)) if follow else 0
    player_xy = (796 + travel, 349)
    bot_xy = (990, 349) if not follow else (701 + travel, 349)
    draw.line((*bot_xy, *player_xy), '#789883', width=4)
    point(draw, (round(mix(player_xy[0], bot_xy[0], (time * .6) % 1)), 349), 5, GOLD)
    actor(draw, player_xy, 'Você', GOLD)
    actor(draw, bot_xy, 'Bot', MINT)
    text = 'Caminhe perto para manter o grupo.' if follow else 'Use o convite normal da party.'
    rounded(draw, (644, 465, 1174, 521), INK, HAIRLINE)
    label(draw, (667, 484), text, CREAM, 21)


def command_scene(draw, time):
    section(draw, 'Pedido no chat', 'Um objetivo por vez')
    rounded(draw, (642, 244, 1174, 438), '#11241f', '#537461', 18)
    label(draw, (668, 273), 'Líder da party', GOLD, 18)
    command = '/brain fique aqui por um momento'
    length = max(1, round(len(command) * min(1., time / 1.2)))
    label(draw, (669, 328), command[:length], CREAM, 24)
    if int(time * 2) % 2 == 0 and time < 2.65:
        x = 671 + font('mono', 24).getlength(command[:length])
        draw.line((x, 325, x, 354), MINT, width=2)
    draw.line((668, 397, 1148, 397), HAIRLINE, width=1)
    label(draw, (668, 469), 'Digite e pressione Enter.', MINT, 21)


def draw_panel(image, step, time):
    overlay, mask = terrain()
    image.paste(overlay, PANEL[:2], mask)
    draw = ImageDraw.Draw(image)
    rounded(draw, PANEL, None, '#4c6756', radius=28)
    if step.panel == 'catalog':
        cards(draw, 'Catálogo de caças', 'Três perguntas para escolher', (
            ('Nível', 'Cabe na fase do personagem?'),
            ('Cidade', 'Exemplo do catálogo: Venore'),
            ('Retorno', 'Como volto ao depot?'),
        ), time)
    elif step.panel == 'game_map':
        game_map_scene(image, draw, time)
    elif step.panel == 'return':
        return_scene(draw, time)
    elif step.panel == 'pack':
        supply_scene(draw, time)
    elif step.panel in ('party', 'follow'):
        party_scene(draw, time, follow=step.panel == 'follow')
    elif step.panel == 'command':
        command_scene(draw, time)
    elif step.panel == 'status':
        cards(draw, 'Observe o resultado', 'A resposta e a ação têm etapas', (
            ('Pedido enviado', 'A mensagem chegou ao sistema.'),
            ('Pedido aceito?', 'O servidor verifica se pode agir.'),
            ('Ação concluída?', 'Confira o resultado no jogo.'),
        ), time)


def scene(clip, index, age):
    step = clip.steps[index]
    image = backdrop().copy()
    draw_panel(image, step, age)
    draw = ImageDraw.Draw(image)
    compass(draw, 87, 57)
    label(draw, (115, 47), 'GUIA DO AVENTUREIRO', GOLD, 20)
    draw.text((1206, 48), clip.name, font=font('body', 22), fill=CREAM, anchor='rt')
    text_x = 72 + round(12 * (1 - smooth(age / .44)))
    label(draw, (text_x, 177), f'PASSO {index + 1} DE {len(clip.steps)}', MINT, 18)
    title = font('title', 59)
    title_lines = lines_for(step.title, 508, title)
    for row, line in enumerate(title_lines):
        draw.text((text_x, 220 + 68 * row), line, font=title, fill=CREAM, anchor='lt')
    body = font('body', 27)
    body_y = 244 + 68 * len(title_lines)
    description = lines_for(step.description, 463, body)
    for row, line in enumerate(description):
        draw.text((text_x, body_y + 37 * row), line, font=body, fill='#c7d5c5', anchor='lt')
    key_y = body_y + 37 * len(description) + 24
    key_width = font('mono', 19).getlength(step.anchor) + 29
    rounded(draw, (text_x, key_y, text_x + key_width, key_y + 38), '#24362a', '#586953', 9)
    label(draw, (text_x + 14, key_y + 10), step.anchor, GOLD, 19)
    label(draw, (72, 650), 'Canary  /  Manual do jogador', MUTED, 17)
    for number in range(len(clip.steps)):
        start = 971 + number * 60
        progress = 1 if number < index else min(1., age * FPS / STEP_FRAMES) if number == index else 0
        rounded(draw, (start, 658, start + 49, 662), '#42574b', radius=2)
        end = start + 49 * progress
        if end > start:
            rounded(draw, (start, 658, end, 662), GOLD if number == index else MINT, radius=2)
    return image


def timestamp(seconds):
    milliseconds = round(seconds * 1000)
    return f'{milliseconds // 60000:02d}:{milliseconds // 1000 % 60:02d}.{milliseconds % 1000:03d}'


def cues(clip):
    blocks = ['WEBVTT']
    for index, step in enumerate(clip.steps):
        start = timestamp(index * STEP_FRAMES / FPS + .08)
        end = timestamp((index + 1) * STEP_FRAMES / FPS - .10)
        commands = f'\n{step.anchor}' if step.anchor.startswith('/brain') else ''
        blocks.append(f'{start} --> {end}\n{step.description}{commands}')
    return '\n\n'.join(blocks) + '\n'


def sound(path, total_frames):
    """Quiet two-note cues at each transition. All instructions are visual."""
    rate = 32000
    samples = array('h', [0]) * (round(total_frames / FPS * rate))
    for index in range(total_frames // STEP_FRAMES):
        for note, pitch in enumerate((440, 659.25)):
            start = round((index * STEP_FRAMES / FPS + .19 + note * .15) * rate)
            length = round(rate * .41)
            for j in range(length):
                t = j / rate
                envelope = min(1, t / .055) * (1 - t / .41) ** 2
                tone = sin(2 * pi * pitch * t) + .18 * sin(4 * pi * pitch * t)
                samples[start + j] += round(1000 * envelope * tone)
    with wave.open(str(path), 'wb') as output:
        output.setparams((1, 2, rate, len(samples), 'NONE', 'not compressed'))
        output.writeframes(samples.tobytes())


def render(clip, output):
    output.mkdir(parents=True, exist_ok=True)
    total_frames = len(clip.steps) * STEP_FRAMES
    scene(clip, 0, 1.5).save(output / f'{clip.slug}.webp', quality=88, method=6)
    (output / f'{clip.slug}.vtt').write_text(cues(clip), encoding='utf-8')
    encoder = imageio_ffmpeg.get_ffmpeg_exe()
    with TemporaryDirectory() as work:
        audio = Path(work) / 'cue.wav'
        sound(audio, total_frames)
        command = [
            encoder, '-hide_banner', '-loglevel', 'error', '-y', '-f', 'rawvideo',
            '-pix_fmt', 'rgb24', '-s', f'{WIDTH}x{HEIGHT}', '-r', str(FPS), '-i', '-',
            '-i', str(audio), '-c:v', 'libx264', '-crf', '20', '-preset', 'fast', '-threads', '3',
            '-pix_fmt', 'yuv420p', '-c:a', 'aac', '-b:a', '48k', '-movflags', '+faststart',
            '-metadata', f'title={clip.name}', str(output / f'{clip.slug}.mp4'),
        ]
        with subprocess.Popen(command, stdin=subprocess.PIPE) as pipe:
            for frame in range(total_frames):
                index, within_step = divmod(frame, STEP_FRAMES)
                image = scene(clip, index, within_step / FPS)
                if index and within_step < 7:
                    previous = scene(clip, index - 1, STEP_FRAMES / FPS)
                    image = Image.blend(previous, image, smooth((within_step + 1) / 8))
                pipe.stdin.write(image.tobytes())
            pipe.stdin.close()
            if pipe.wait():
                raise subprocess.CalledProcessError(pipe.returncode, command)


def embed_captions(guide: Path):
    # Local file origins cannot request sibling WebVTT files in Chromium.
    path = guide / 'index.html'
    html = path.read_text(encoding='utf-8')
    for clip in CLIPS:
        vtt = f'assets/video/{clip.slug}.vtt'
        text = (guide / vtt).read_text(encoding='utf-8')
        marker = f'data-caption-file="{vtt}" src="'
        html, count = re.subn(re.escape(marker) + '[^"]*', marker + 'data:text/vtt;charset=utf-8,' + quote(text, safe=''), html)
        if count != 1:
            raise ValueError(f'Missing caption track for {vtt}')
    path.write_text(html, encoding='utf-8')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('clips', nargs='*', help='Optional clip filenames without extension')
    parser.add_argument('--output', type=Path, default=Path(__file__).resolve().parents[1] / 'assets' / 'video')
    args = parser.parse_args()
    selected = [clip for clip in CLIPS if not args.clips or clip.slug in args.clips]
    if not selected:
        parser.error('No matching clip')
    for clip in selected:
        render(clip, args.output)
    guide = Path(__file__).resolve().parents[1]
    if args.output.resolve() == guide / 'assets/video':
        embed_captions(guide)
