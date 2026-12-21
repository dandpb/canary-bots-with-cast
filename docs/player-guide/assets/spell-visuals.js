(() => {
  'use strict';

  const mount = document.getElementById('spell-visuals');
  const rowsContainer = document.getElementById('spell-rows');
  if (!mount || !rowsContainer) return;
  const nativeSpells = window.canaryGuideNativeSpells || {};

  const moves = {
    'utevo lux': ['light', '#ffd18a', 'A luz se abre ao redor de quem conjura.'],
    'exani tera': ['rope', '#e0b583', 'A subida começa em um ponto próprio de corda.'],
    'exana pox': ['cleanse', '#acd884', 'A cura remove o envenenamento de quem conjura.'],
    'utani hur': ['speed', '#d3eaa1', 'O efeito aumenta a velocidade de quem conjura.'],
    'exura infir': ['heal', '#a1e7a5', 'A cura é aplicada a quem conjura.'],
    'exura': ['heal', '#a7efb6', 'A cura é aplicada a quem conjura.'],
    'exura infir ico': ['heal', '#e5daa7', 'A cura é aplicada ao Knight que conjura.'],
    'exura ico': ['heal', '#acdf9d', 'A cura é aplicada ao Knight que conjura.'],
    'exori ico': ['close', '#efac83', 'O golpe concentra o efeito no alvo próximo.'],
    'exeta res': ['taunt', '#f8cb84', 'A provocação parte do Elite Knight e chama a atenção de criaturas próximas.'],
    'exori hur': ['projectile', '#ecba8b', 'O ataque direcionado parte do Knight em direção ao alvo.'],
    'exori': ['burst', '#f1aa82', 'O ataque em área se espalha ao redor do Knight.'],
    'exori infir con': ['projectile', '#e3bd83', 'A lança espectral segue em direção ao alvo.'],
    'exori con': ['projectile', '#ffd28b', 'A lança espectral segue em direção ao alvo.'],
    'exura san': ['heal', '#f9db91', 'A cura é aplicada ao Paladin que conjura.'],
    'exori san': ['projectile', '#ffe79c', 'O projétil sagrado segue em direção ao alvo.'],
    'exevo mas san': ['burst', '#f5d486', 'A magia sagrada atinge uma área ao redor do Paladin.'],
    'exori infir tera': ['strike', '#c3d49a', 'O dano de terra se concentra no alvo.'],
    'exori tera': ['strike', '#b6df89', 'O dano de terra se concentra no alvo.'],
    'exura sio "Nome"': ['ally', '#9cedb9', 'A cura é aplicada ao outro jogador cujo nome foi informado.'],
    'exevo frigo hur': ['wave', '#a8e8fc', 'A onda de gelo segue na direção em que o Druid olha.'],
    'exura vita': ['heal', '#bbf5ba', 'A cura forte é aplicada a quem conjura.'],
    'exori infir vis': ['strike', '#cbb8fb', 'O dano de energia se concentra no alvo.'],
    'exori vis': ['strike', '#d5b7fb', 'O dano de energia se concentra no alvo.'],
    'exori flam': ['strike', '#ffa980', 'O dano de fogo se concentra no alvo.'],
    'utamo vita': ['ward', '#a2dfed', 'A proteção de quem conjura absorve dano usando mana.'],
    'exevo flam hur': ['wave', '#ffad74', 'A onda de fogo segue na direção em que o Sorcerer olha.'],
    'exevo vis lux': ['beam', '#cdb5ff', 'O feixe elétrico segue em linha à frente do Sorcerer.'],
    'exori infir pug': ['harmonyGain', '#e8cf9a', 'O golpe exige um alvo adjacente e gera Harmony.'],
    'exori infir nia': ['harmonySpend', '#f2bb85', 'O golpe exige um alvo adjacente e gasta Harmony.'],
    'exori pug': ['harmonyGain', '#e9cf9b', 'O golpe exige um alvo adjacente e gera Harmony.'],
    'exori nia': ['harmonySpend', '#ffbf88', 'O golpe exige um alvo adjacente e gasta Harmony.'],
    'exura tio sio "Nome"': ['ally', '#d6eda5', 'A cura de Monk é aplicada ao outro jogador cujo nome foi informado.'],
    'exori mas pug': ['harmonyBurst', '#ebd198', 'O golpe atinge a área na direção em que o Monk olha e gera Harmony.'],
  };

  const spells = [...rowsContainer.querySelectorAll('tr')].flatMap(row => {
    const title = row.querySelector('th');
    const words = title?.querySelector('code')?.textContent;
    if (!moves[words]) return [];
    const name = title.firstChild.textContent.trim();
    const [shape, color, text] = moves[words];
    return [{ row, title, name, words, shape, color, text }];
  });
  if (!spells.length) return;

  mount.innerHTML = `
    <section class="spell-visuals-panel" aria-labelledby="spell-visuals-heading">
      <h4 id="spell-visuals-heading">Veja a magia em ação</h4>
      <div class="spell-visuals-layout">
        <div class="spell-visuals-native">
          <h5>Sprites do cliente 15.25</h5>
          <div class="spell-visuals-media"></div>
          <p class="spell-visuals-native-note"></p>
        </div>
        <div class="spell-visuals-selection">
          <label for="spell-visuals-choice">Magia para visualizar</label>
          <select class="spell-visuals-select" id="spell-visuals-choice"></select>
          <canvas class="spell-visuals-stage" width="630" height="270" aria-hidden="true"></canvas>
          <p class="spell-visuals-info"><code></code> <span></span></p>
          <div class="spell-visuals-controls">
            <button type="button" class="spell-visuals-play">Animar magia</button>
            <button type="button" class="spell-visuals-step">Avançar etapa</button>
          </div>
          <p class="spell-visuals-status" role="status"></p>
          <p class="spell-visuals-note">Esquema de posicionamento. A distância e o tempo são ilustrativos.</p>
        </div>
      </div>
    </section>`;
  mount.querySelector('.spell-visuals-native').hidden = !window.canaryGuideNativeSpells;
  const mediaHost = mount.querySelector('.spell-visuals-media');
  const nativeMedia = window.canaryGuideNativeMedia?.create(mediaHost);
  const nativeNote = mount.querySelector('.spell-visuals-native-note');
  const choice = mount.querySelector('.spell-visuals-select');
  const stage = mount.querySelector('.spell-visuals-stage');
  const context = stage.getContext('2d');
  const wordsLabel = mount.querySelector('.spell-visuals-info code');
  const effectLabel = mount.querySelector('.spell-visuals-info span');
  const play = mount.querySelector('.spell-visuals-play');
  const step = mount.querySelector('.spell-visuals-step');
  const status = mount.querySelector('.spell-visuals-status');
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
  const steps = [0, .5, 1];
  let current;
  let frame = 0;
  let position = 0;
  let previousTime;

  function trace(color, width, points) {
    context.strokeStyle = color;
    context.lineWidth = width;
    context.lineCap = 'round';
    context.lineJoin = 'round';
    context.beginPath();
    points.forEach(([x, y], index) => index ? context.lineTo(x, y) : context.moveTo(x, y));
    context.stroke();
  }

  function disk(x, y, radius, fill, outline) {
    context.beginPath();
    context.arc(x, y, radius, 0, Math.PI * 2);
    if (fill) {
      context.fillStyle = fill;
      context.fill();
    }
    if (outline) {
      context.strokeStyle = outline;
      context.lineWidth = 2.5;
      context.stroke();
    }
  }

  function token(x, y, name, color) {
    disk(x, y, 26, '#142c22', color);
    context.fillStyle = color;
    context.font = 'bold 17px system-ui';
    context.textAlign = 'center';
    context.textBaseline = 'middle';
    context.fillText(name, x, y);
  }

  function halo(x, y, radius, color) {
    context.globalAlpha = .12;
    disk(x, y, radius, color);
    context.globalAlpha = .74;
    disk(x, y, radius, null, color);
    context.globalAlpha = 1;
  }

  function spark(x, y, size, color) {
    trace(color, 2.5, [[x - size, y], [x + size, y]]);
    trace(color, 2.5, [[x, y - size], [x, y + size]]);
  }

  function draw(progress) {
    if (!context) return;
    const width = stage.width;
    const height = stage.height;
    context.clearRect(0, 0, width, height);
    context.fillStyle = '#0d2118';
    context.fillRect(0, 0, width, height);
    for (let x = 15; x < width; x += 30) trace('#20372c', 1, [[x, 0], [x, height]]);
    for (let y = 15; y < height; y += 30) trace('#20372c', 1, [[0, y], [width, y]]);
    if (!current) return;

    const { shape, color } = current;
    const solo = ['heal', 'cleanse', 'ward', 'light', 'speed', 'rope'].includes(shape);
    const adjacent = ['close', 'harmonyGain', 'harmonySpend', 'harmonyBurst', 'burst', 'taunt'].includes(shape);
    const sourceX = shape === 'speed' ? 140 + 235 * progress : solo ? 315 : 165;
    const sourceY = shape === 'rope' ? 183 - 90 * progress : 136;
    const targetX = adjacent ? 250 : 445;
    const targetY = 136;

    if (shape === 'rope') {
      trace('#bea881', 3, [[sourceX, 61], [sourceX, 215]]);
      disk(sourceX, 215, 36, '#06100c', '#597361');
      for (let y = 62; y <= 180; y += 14) trace('#bea881', 1.5, [[sourceX-5, y], [sourceX+5, y]]);
    }

    if (progress > 0) {
      const pulse = .7 + .3 * Math.sin(progress * Math.PI);
      if (['heal', 'ally', 'cleanse', 'light'].includes(shape)) {
        const x = shape === 'ally' ? targetX : sourceX;
        const y = sourceY;
        halo(x, y, (shape === 'light' ? 99 : 64) * pulse, color);
        if (shape !== 'light') {
          spark(x-47, y-26-18*progress, 7, color);
          spark(x+48, y-19-23*progress, 8, color);
        }
        if (shape === 'cleanse') {
          context.globalAlpha = 1 - progress;
          disk(x-30-48*progress, y+40, 6, '#9b9b54');
          disk(x+32+44*progress, y+46, 8, '#9b9b54');
          context.globalAlpha = 1;
        }
      } else if (shape === 'projectile') {
        const x = sourceX + (targetX-sourceX) * progress;
        const y = sourceY - 39 * Math.sin(progress * Math.PI);
        trace(color, 5, [[x-22, y+9], [x, y]]);
        disk(x, y, 7, color);
        if (progress > .82) halo(targetX, targetY, 41, color);
      } else if (['wave', 'beam', 'harmonyBurst'].includes(shape)) {
        const reach = (shape === 'harmonyBurst' ? 148 : 310) * progress;
        const spread = shape === 'beam' ? 16 : 16 + 70 * progress;
        const edge = sourceX + reach;
        context.globalAlpha = .39;
        context.fillStyle = color;
        context.beginPath();
        context.moveTo(sourceX, sourceY-7);
        context.lineTo(edge, sourceY-spread);
        context.lineTo(edge+14, sourceY);
        context.lineTo(edge, sourceY+spread);
        context.lineTo(sourceX, sourceY+7);
        context.closePath();
        context.fill();
        context.globalAlpha = 1;
        trace(color, 3, [[sourceX, sourceY], [edge+9, sourceY]]);
      } else if (['burst', 'taunt'].includes(shape)) {
        halo(sourceX, sourceY, 36+90*progress, color);
        if (shape !== 'taunt') halo(sourceX, sourceY, 27+56*progress, color);
      } else if (shape === 'ward') {
        halo(sourceX, sourceY, 52*pulse, color);
        const x = sourceX;
        const y = sourceY;
        trace(color, 3, [[x-44,y+12],[x-51,y-25],[x,y-58],[x+51,y-25],[x+44,y+12],[x,y+57],[x-44,y+12]]);
      } else if (shape === 'speed') {
        context.globalAlpha = .63;
        for (const offset of [-18, 0, 18]) trace(color, 3, [[sourceX-87,sourceY+offset],[sourceX-23,sourceY+offset]]);
        context.globalAlpha = 1;
      } else if (shape !== 'rope') {
        halo(targetX, targetY, 32 + 18*pulse, color);
        spark(targetX+22, targetY-25, 8*pulse, color);
      }
    }

    token(sourceX, sourceY, 'Você', '#f2d59d');
    if (!solo) token(targetX, targetY, shape === 'ally' ? 'Aliado' : 'Alvo', shape === 'ally' ? '#abdfad' : '#e7aa94');
    if (shape.startsWith('harmony') && progress >= .5) {
      const direction = shape === 'harmonySpend' ? '−' : '+';
      context.fillStyle = color;
      context.font = 'bold 19px system-ui';
      context.textBaseline = 'middle';
      context.textAlign = 'center';
      context.fillText(`${direction} Harmony`, sourceX, 222);
    }
  }

  function controls() {
    play.hidden = reduced.matches || !context;
    step.hidden = !context;
    play.disabled = !current;
    step.disabled = !current;
    play.textContent = frame ? 'Pausar' : position >= 1 ? 'Rever magia' : position > 0 ? 'Continuar' : 'Animar magia';
    step.textContent = position >= 1 ? 'Voltar ao início' : 'Avançar etapa';
  }

  function stop() {
    cancelAnimationFrame(frame);
    frame = 0;
    previousTime = undefined;
    controls();
  }

  function activeSpell(spell) {
    current = spell;
    position = 0;
    stop();
    const record = spell && nativeSpells[spell.words.split(' "')[0]];
    const empty = spell ? 'Sprites indisponíveis nesta cópia do guia.' : 'Selecione uma magia para ver seus sprites.';
    const sequences = record?.sequences ?? [];
    if (nativeMedia) nativeMedia.set([
      ...sequences.filter(sequence => sequence.kind === 'effect'),
      ...sequences.filter(sequence => sequence.kind !== 'effect'),
    ], {empty});
    else mediaHost.textContent = empty;
    nativeNote.textContent = record?.note || '';
    wordsLabel.textContent = spell?.words ?? '';
    wordsLabel.hidden = !spell;
    effectLabel.textContent = spell?.text ?? 'Altere os filtros para escolher uma magia.';
    status.textContent = spell && reduced.matches ? 'Use as etapas para ver o efeito sem movimento.' : '';
    draw(0);
  }

  function refreshChoices() {
    const visible = spells.filter(spell => !spell.row.hidden);
    choice.replaceChildren();
    choice.disabled = !visible.length;
    for (const { name, words } of visible) choice.add(new Option(name, words));
    const selected = visible.includes(current) ? current : visible[0];
    if (selected) choice.value = selected.words;
    if (selected !== current || !selected) activeSpell(selected);
  }

  choice.addEventListener('change', () => activeSpell(spells.find(spell => spell.words === choice.value)));

  function tick(time) {
    if (previousTime !== undefined) position = Math.min(1, position + (time - previousTime) / 1750);
    previousTime = time;
    draw(position);
    if (position < 1) {
      frame = requestAnimationFrame(tick);
      return;
    }
    frame = 0;
    controls();
    status.textContent = 'Efeito concluído.';
  }

  play.addEventListener('click', () => {
    if (frame) {
      stop();
      status.textContent = 'Animação pausada.';
      return;
    }
    if (position >= 1) position = 0;
    previousTime = undefined;
    frame = requestAnimationFrame(tick);
    controls();
    status.textContent = 'Mostrando o efeito.';
  });

  step.addEventListener('click', () => {
    stop();
    position = steps.find(value => value > position + .001) ?? 0;
    draw(position);
    controls();
    const stageName = ['Preparação', 'Efeito', 'Resultado'][steps.indexOf(position)];
    status.textContent = `${stageName} da magia.`;
  });

  reduced.addEventListener('change', () => {
    stop();
    status.textContent = reduced.matches && current ? 'Use as etapas para ver o efeito sem movimento.' : '';
  });

  for (const spell of spells) {
    const sequences = nativeSpells[spell.words.split(' "')[0]]?.sequences ?? [];
    const icon = sequences.find(sequence => sequence.kind === 'icon');
    if (icon) {
      const thumbnail = document.createElement('img');
      thumbnail.className = 'spell-original-icon';
      thumbnail.src = icon.src;
      thumbnail.alt = '';
      thumbnail.width = icon.width;
      thumbnail.height = icon.height;
      thumbnail.loading = 'lazy';
      spell.title.prepend(thumbnail);
    } else if (sequences.length && window.canaryGuideNativeMedia?.thumbnail) {
      const thumbnail = window.canaryGuideNativeMedia.thumbnail(sequences[0]);
      thumbnail.classList.add('spell-original-icon');
      spell.title.prepend(thumbnail);
    }
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'spell-visuals-row-action';
    button.textContent = 'Ver efeito';
    button.setAttribute('aria-label', `Ver efeito de ${spell.name}`);
    button.addEventListener('click', () => {
      choice.value = spell.words;
      activeSpell(spell);
      mount.scrollIntoView({ block: 'start', behavior: 'instant' });
      choice.focus({ preventScroll: true });
    });
    spell.title.append(button);
  }

  new MutationObserver(refreshChoices).observe(rowsContainer, { subtree: true, attributes: true, attributeFilter: ['hidden'] });
  refreshChoices();
})();
