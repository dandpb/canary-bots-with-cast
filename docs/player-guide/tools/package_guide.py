"""Package the player guide and the existing floor maps for offline reading."""

import re
from argparse import ArgumentParser
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile


GUIDE = Path(__file__).resolve().parents[1]
REPOSITORY = GUIDE.parents[1]
WORLD_MAP_FLOORS = 'deployment/web/plugins/worldmap/static/floors'
GUIDE_FILES = (
    'assets/atlas.js',
    'assets/bestiario.css',
    'assets/bestiario.js',
    'assets/capa.png',
    'assets/guia.css',
    'assets/guia.js',
    'assets/item-data.js',
    'assets/itens.css',
    'assets/itens.js',
    'assets/monster-data.js',
    'assets/native-media.css',
    'assets/native-media.js',
    'assets/spell-visuals.css',
    'assets/spell-visuals.js',
)
NATIVE_MANIFESTS = ('assets/native-monsters.js', 'assets/native-spells.js')
PUBLIC_PDF = 'guia-de-iniciantes-publico.pdf'
LOCAL_PDF = 'guia-de-iniciantes.pdf'
MAP_LICENSE = 'deployment/web/voxel-explorer/public/data/LICENSE-map.txt'
NATIVE_SPRITE = re.compile(r'"src"\s*:\s*"(assets/native/(?:monsters|spells)/[\w/-]+\.png)"')


def entry(with_client_assets: bool) -> str:
    page = (GUIDE / 'index.html').read_text(encoding='utf-8')
    if with_client_assets:
        marker = '<!-- Local client catalogs -->'
        if page.count(marker) != 1:
            raise ValueError('Local catalog insertion point is missing')
        tags = '\n  '.join(f'<script defer src="{name}"></script>' for name in NATIVE_MANIFESTS)
        page = page.replace(marker, tags).replace(PUBLIC_PDF, LOCAL_PDF)
    return page


def client_files() -> set[str]:
    names = set(NATIVE_MANIFESTS)
    for name in NATIVE_MANIFESTS:
        manifest = (GUIDE / name).read_text(encoding='utf-8')
        images = NATIVE_SPRITE.findall(manifest)
        if not images:
            raise ValueError(f'No original client media in {name}')
        names.update(images)
    return names


def package(output: Path, with_client_assets: bool) -> None:
    floor_files = [
        REPOSITORY / WORLD_MAP_FLOORS / f'floor-{floor:02}.png' for floor in range(16)
    ]
    license_file = REPOSITORY / MAP_LICENSE
    data = (GUIDE / 'assets/map-data.js').read_text(encoding='utf-8')
    prefix = f'../../{WORLD_MAP_FLOORS}/'
    if data.count(prefix) != len(floor_files):
        raise ValueError('Map data must include a legacy World Map path for each floor')
    pdf = LOCAL_PDF if with_client_assets else PUBLIC_PDF
    extra = sorted(client_files()) if with_client_assets else []
    required_files = [GUIDE / name for name in (*GUIDE_FILES, pdf, *extra)]
    item_icons = sorted((GUIDE / 'assets/item-icons').glob('*.png'))
    if not item_icons:
        raise FileNotFoundError('Run tools/build_item_icons.py to prepare the item icons')
    video_files = [
        GUIDE / 'assets' / 'video' / f'{name}.{extension}'
        for name in ('planeje-sua-caca', 'use-o-brain')
        for extension in ('mp4', 'vtt', 'webp')
    ]
    for path in required_files + video_files + floor_files + [license_file]:
        if not path.is_file():
            raise FileNotFoundError(path)

    with ZipFile(output, 'w', compression=ZIP_DEFLATED, compresslevel=6) as archive:
        for path in required_files + video_files + item_icons:
            archive.write(path, path.relative_to(GUIDE).as_posix())
        for path in floor_files:
            archive.write(path, f'assets/mapa/{path.name}')
        archive.write(license_file, 'assets/mapa/LICENSE-map.txt')
        archive.write(REPOSITORY / 'LICENSE', 'LICENSE')
        archive.write(REPOSITORY / 'THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_NOTICES.md')
        archive.writestr('index.html', entry(with_client_assets).replace(f'../../{MAP_LICENSE}', 'assets/mapa/LICENSE-map.txt'))
        archive.writestr('assets/map-data.js', data.replace(prefix, 'assets/mapa/'))
        archive.writestr(
            'LEIA-ME.txt',
            'Guia Canary\n\nExtraia todos os arquivos e abra index.html no navegador.\n'
            f'{pdf} é a edição A4. Os vídeos também estão em assets/video.\n'
            'Cartografia: TibiaMaps.io / tibia-map-data, Copyright Mathias Bynens (MIT).\n'
            'Leia assets/mapa/LICENSE-map.txt para os termos da cartografia.\n'
            + ('Esta cópia contém visuais da instalação particular do cliente. Uso local.\n' if with_client_assets else ''),
        )


def main() -> None:
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, nargs='?', help='Destination ZIP file')
    parser.add_argument('--with-client-assets', action='store_true', help='Include generated client visuals for private local use')
    parser.add_argument('--local-html', action='store_true', help='Write index-local.html for reading local client visuals in the checkout')
    args = parser.parse_args()
    if args.local_html:
        if args.output or args.with_client_assets:
            parser.error('--local-html writes a local entry only; use a separate command to create a ZIP')
        for name in (*NATIVE_MANIFESTS, LOCAL_PDF):
            if not (GUIDE / name).is_file():
                raise FileNotFoundError(GUIDE / name)
        output = GUIDE / 'index-local.html'
        output.write_text(entry(True), encoding='utf-8')
    else:
        if not args.output:
            parser.error('provide the destination ZIP file')
        output = args.output
        package(output, args.with_client_assets)
    print(output.resolve())


if __name__ == '__main__':
    main()
