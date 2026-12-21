(() => {
  'use strict';

  const host = document.querySelector('#bestiario-app');
  if (!host) return;

  const hunts = window.canaryGuideMap?.hunts ?? [];
  const profiles = window.canaryGuideMonsters ?? {};
  const targetNames = window.canaryGuideMonsterTargets ?? {};
  const nativeMonsters = window.canaryGuideNativeMonsters ?? {};
  const associatedHunts = new Map();
  for (const hunt of hunts) {
    const names = new Set(hunt.targets.flatMap(name => targetNames[name] ?? [name]));
    for (const name of names) {
      if (!associatedHunts.has(name)) associatedHunts.set(name, []);
      associatedHunts.get(name).push(hunt);
    }
  }
  if (!associatedHunts.size) {
    host.textContent = 'O catálogo está indisponível. Consulte os exemplos do PDF para imprimir.';
    return;
  }

  const elements = {
    physical: 'Físico', fire: 'Fogo', earth: 'Terra', poison: 'Veneno', energy: 'Energia',
    ice: 'Gelo', holy: 'Sagrado', death: 'Morte', drown: 'Afogamento',
    lifedrain: 'Dreno de vida', manadrain: 'Dreno de mana', healing: 'Cura',
    paralysis: 'Paralisia', paralyze: 'Paralisia', drunk: 'Embriaguez',
    bleeding: 'Sangramento', burning: 'Queimadura', curse: 'Maldição', cursed: 'Maldição',
    freezing: 'Congelamento', dazzled: 'Ofuscamento', invisible: 'Invisibilidade',
    invisiblecondition: 'Invisibilidade', outfit: 'Transformação visual',
  };
  const genericAbilities = {
    melee: 'Corpo a corpo', combat: 'Ataque', condition: 'Efeito de condição',
    speed: 'Alteração de velocidade', skill: 'Alteração de habilidade',
    healing: 'Cura', strength: 'Fortalecimento', invisible: 'Invisibilidade',
  };
  const routeKinds = { hunt: 'Caça', quest: 'Quest', traveling: 'Deslocamento' };
  const firstMonsters = ['Swamp Troll', 'Wasp', 'Rotworm', 'Carrion Worm', 'Marsh Stalker', 'Mountain Troll'];
  const quickPicks = [...firstMonsters, 'Swampling', 'Amazon', 'Ancient Scarab'];
  const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');
  const collator = new Intl.Collator('pt-BR', { numeric: true, sensitivity: 'base' });
  const number = new Intl.NumberFormat('pt-BR');
  const names = [...associatedHunts.keys()].sort(collator.compare);
  const normalized = text => text.normalize('NFD').replace(/\p{Diacritic}/gu, '').replace(/\s+/g, ' ').toLowerCase().trim();
  const nameSearch = new Map(names.map(name => [name, [normalized(name)]]));
  for (const [alias, resolved] of Object.entries(targetNames)) {
    if (resolved.length === 1 && nameSearch.has(resolved[0])) nameSearch.get(resolved[0]).push(normalized(alias));
  }
  const nameBySearch = new Map([...nameSearch].flatMap(([name, keys]) => keys.map(key => [key, name])));
  const labels = value => Object.hasOwn(elements, value) ? elements[value] : String(value);
  const pageSize = 8;
  let selected = firstMonsters.find(name => associatedHunts.has(name)) ?? names[0];
  let matches = names;
  let visibleCount = pageSize;
  let searchTimer;
  let encounterOptions = [];
  let encounterFrame = 0;
  let encounterTimer;

  // This template is static. Catalog and form values are assigned as text below.
  host.innerHTML = `
    <div class="bestiary-picks" role="group" aria-label="Atalhos de monstros"></div>
    <div class="bestiary-layout">
      <div class="bestiary-directory">
        <form class="bestiary-search" role="search" aria-label="Buscar monstros">
          <label for="bestiary-query">Nome do monstro</label>
          <input id="bestiary-query" type="search" placeholder="Ex.: Rotworm" autocomplete="off" autocorrect="off" autocapitalize="none" spellcheck="false" enterkeyhint="search">
        </form>
        <p class="bestiary-status" role="status"></p>
        <ul class="bestiary-list" aria-label="Monstros encontrados"></ul>
        <button type="button" class="button button-small bestiary-more" hidden>Mostrar mais monstros</button>
      </div>
      <article id="bestiary-perfil" class="bestiary-profile" aria-labelledby="bestiary-name">
        <header>
          <h3 id="bestiary-name" tabindex="-1"></h3>
          <dl class="bestiary-stats"></dl>
        </header>
        <div class="bestiary-visuals">
          <section class="bestiary-native" aria-labelledby="bestiary-native-title">
            <h4 id="bestiary-native-title">Sprites do jogo</h4>
            <div id="bestiary-native-preview">A aparência original está indisponível.</div>
          </section>
          <section class="bestiary-encounter" aria-labelledby="bestiary-encounter-title">
            <h4 id="bestiary-encounter-title">Como a habilidade funciona</h4>
            <div class="bestiary-arena" aria-hidden="true" data-frame="0">
              <div class="bestiary-arena-labels"><span>Monstro</span><span>Jogador</span></div>
              <div class="bestiary-arena-track bestiary-arena-monster"><span>M</span></div>
              <div class="bestiary-arena-track bestiary-arena-player"><span>J</span></div>
              <div class="bestiary-arena-track bestiary-arena-effect"><span></span></div>
              <div class="bestiary-arena-impact"></div>
            </div>
            <div class="bestiary-encounter-controls">
              <label for="bestiary-ability">Habilidade</label>
              <select id="bestiary-ability"></select>
              <div class="bestiary-play-controls">
                <button type="button" class="button button-small bestiary-play">Animar</button>
                <button type="button" class="button button-small bestiary-step">Avançar etapa</button>
              </div>
            </div>
            <p class="bestiary-encounter-status" role="status"></p>
            <p class="small bestiary-encounter-note">Esquema de combate. Distância e ritmo ilustrativos.</p>
          </section>
        </div>
        <div class="bestiary-tactics">
          <h4>Como lidar</h4>
          <ul></ul>
        </div>
        <div class="bestiary-combat"></div>
        <div class="bestiary-locations">
          <h4>Onde encontrar no catálogo</h4>
          <p class="small">A cidade e o piso são referências da rota. A posição do monstro pode variar no jogo.</p>
          <ul class="bestiary-routes"></ul>
        </div>
      </article>
    </div>`;

  const picks = host.querySelector('.bestiary-picks');
  const form = host.querySelector('.bestiary-search');
  const query = host.querySelector('#bestiary-query');
  const status = host.querySelector('.bestiary-status');
  const results = host.querySelector('.bestiary-list');
  const more = host.querySelector('.bestiary-more');
  const heading = host.querySelector('#bestiary-name');
  const stats = host.querySelector('.bestiary-stats');
  host.querySelector('.bestiary-native').hidden = !window.canaryGuideNativeMonsters;
  const nativePreview = window.canaryGuideNativeMedia?.create(host.querySelector('#bestiary-native-preview'));
  const arena = host.querySelector('.bestiary-arena');
  const abilityControls = host.querySelector('.bestiary-encounter-controls');
  const abilityPicker = host.querySelector('#bestiary-ability');
  const playAbilityButton = host.querySelector('.bestiary-play');
  const stepAbilityButton = host.querySelector('.bestiary-step');
  const abilityStatus = host.querySelector('.bestiary-encounter-status');
  const tactics = host.querySelector('.bestiary-tactics ul');
  const combat = host.querySelector('.bestiary-combat');
  const routes = host.querySelector('.bestiary-routes');

  function element(tag, text = '', className = '') {
    const node = document.createElement(tag);
    node.textContent = text;
    if (className) node.className = className;
    return node;
  }

  function toggleButton(name, className) {
    const button = element('button', name, className);
    button.type = 'button';
    button.dataset.monster = name;
    button.setAttribute('aria-pressed', String(name === selected));
    button.setAttribute('aria-controls', 'bestiary-perfil');
    return button;
  }

  function routeCount(count) {
    return count === 1 ? '1 rota' : `${number.format(count)} rotas`;
  }

  function showMatches() {
    status.textContent = matches.length === 1 ? '1 monstro encontrado' : `${number.format(matches.length)} monstros encontrados`;
    const items = matches.slice(0, visibleCount).map(name => {
      const item = element('li');
      const button = toggleButton(name, 'bestiary-row');
      button.replaceChildren(element('strong', name), element('small', routeCount(associatedHunts.get(name).length)));
      const sequence = nativeMonsters[name]?.sequences?.[0];
      if (sequence && window.canaryGuideNativeMedia?.thumbnail) {
        button.prepend(window.canaryGuideNativeMedia.thumbnail(sequence));
      }
      item.append(button);
      return item;
    });
    results.replaceChildren(...items);
    more.hidden = matches.length <= visibleCount;
  }

  function filterMatches() {
    window.clearTimeout(searchTimer);
    const term = normalized(query.value);
    matches = names.filter(name => nameSearch.get(name).some(key => key.includes(term)));
    visibleCount = pageSize;
    showMatches();
  }

  function describeAbility(ability) {
    const title = Object.hasOwn(genericAbilities, ability.name) ? genericAbilities[ability.name] : ability.name ?? 'Habilidade';
    const specification = [];
    if (ability.type) specification.push(labels(ability.type));
    if (ability.condition && ability.condition !== ability.type) specification.push(labels(ability.condition));
    if (Number.isFinite(ability.range) && ability.range > 0) specification.push(`alcance ${ability.range}`);
    if (Number.isFinite(ability.radius) && ability.radius > 0) specification.push(`área de raio ${ability.radius}`);
    else if (ability.area) specification.push('efeito em área');
    if (Number.isFinite(ability.length) && ability.length > 0) specification.push(`frente de ${ability.length} casas`);
    else if (ability.directional) specification.push('efeito direcional');
    if (Number.isFinite(ability.min) && Number.isFinite(ability.max) && [ability.min, ability.max].some(value => value < 0)) {
      const [low, high] = [Math.abs(ability.min), Math.abs(ability.max)].sort((a, b) => a - b);
      specification.push(`dano no script ${number.format(low)}–${number.format(high)}`);
    }
    return [title, ...specification].join(' · ');
  }

  function appendList(parent, title, items) {
    if (!items.length) return;
    const group = element('div', '', 'bestiary-combat-group');
    const list = element('ul');
    list.append(...[...new Set(items)].map(item => element('li', item)));
    group.append(element('h4', title), list);
    parent.append(group);
  }

  function summonNames(profile) {
    return [
      ...(profile?.summons ?? []).map(summon => summon.name),
      ...(profile?.attacks ?? []).flatMap(attack => attack.summonNames ?? []),
      ...(profile?.defenses ?? []).flatMap(defense => defense.summonNames ?? []),
    ];
  }

  const encounterDescriptions = {
    melee: ['O monstro se aproxima.', 'O golpe acontece de perto.', 'Evite ficar cercado e mantenha a saída livre.'],
    ranged: ['O monstro prepara o golpe à distância.', 'O efeito percorre a linha até o jogador.', 'Use uma curva ou obstáculo para quebrar a linha de visão.'],
    wave: ['O monstro prepara um golpe frontal.', 'O efeito se espalha à frente dele.', 'Saia da frente pelo lado.'],
    area: ['A área aparece ao redor do monstro.', 'O efeito cobre os espaços destacados.', 'Mantenha espaço para se afastar.'],
    targetArea: ['A área aparece perto do alvo.', 'O efeito cobre os espaços destacados.', 'Se estiver em grupo, evite ficar colado ao alvo.'],
    heal: ['O monstro começa a se curar.', 'A cura alcança o próprio monstro.', 'Concentre os ataques na criatura se ela recuperar vida.'],
    summon: ['O monstro prepara a invocação.', 'A criatura invocada aparece perto dele.', 'Abra espaço se novas criaturas cercarem o grupo.'],
    self: ['O monstro prepara uma defesa.', 'O efeito aparece no próprio monstro.', 'Observe a reação da criatura antes de atacar de novo.'],
    effect: ['Uma habilidade está registrada na ficha.', 'O símbolo indica o efeito, sem traçar sua área.', 'Veja na ficha o tipo de efeito que o script informa.'],
  };

  function previewAbility(ability, isDefense) {
    if (ability.summonNames?.length) return 'summon';
    if (ability.name === 'healing' || ability.type === 'healing') return 'heal';
    if (ability.name === 'melee') return 'melee';
    if (ability.directional || ability.length > 0) return 'wave';
    if (ability.area || ability.radius > 0) return ability.target ? 'targetArea' : 'area';
    if (isDefense) return 'self';
    if (ability.range > 1) return 'ranged';
    return 'effect';
  }

  function setEncounterFrame(frame) {
    encounterFrame = frame;
    arena.dataset.frame = String(frame);
    const ability = encounterOptions[Number(abilityPicker.value)];
    if (!ability) {
      abilityStatus.textContent = 'Faltam habilidades confirmadas para demonstrar.';
      return;
    }
    if (frame === 0) {
      abilityStatus.textContent = reducedMotion.matches
        ? 'Use “Avançar etapa” para ver a habilidade sem movimento.'
        : 'Anime a habilidade ou avance uma etapa por vez.';
      return;
    }
    const text = encounterDescriptions[ability.pattern][frame - 1];
    abilityStatus.textContent = frame === 3 && ability.condition ? `${text} Efeito registrado: ${labels(ability.condition).toLowerCase()}.` : text;
  }

  function pauseEncounter() {
    window.clearTimeout(encounterTimer);
    encounterTimer = undefined;
    arena.dataset.playing = 'false';
    abilityStatus.setAttribute('aria-live', 'polite');
    playAbilityButton.textContent = 'Animar';
  }

  function playEncounter() {
    if (encounterTimer) {
      pauseEncounter();
      return;
    }
    if (reducedMotion.matches || !encounterOptions.length) return;
    if (encounterFrame === 3) setEncounterFrame(0);
    arena.dataset.playing = 'true';
    abilityStatus.setAttribute('aria-live', 'off');
    playAbilityButton.textContent = 'Pausar';
    const advance = () => {
      if (encounterFrame < 2) {
        setEncounterFrame(encounterFrame + 1);
        encounterTimer = window.setTimeout(advance, 850);
      } else {
        pauseEncounter();
        setEncounterFrame(3);
      }
    };
    encounterTimer = window.setTimeout(advance, 300);
  }

  function selectEncounterAbility() {
    pauseEncounter();
    const ability = encounterOptions[Number(abilityPicker.value)];
    arena.dataset.pattern = ability?.pattern ?? '';
    arena.dataset.element = ability?.element ?? '';
    arena.dataset.condition = ability?.condition ?? '';
    playAbilityButton.disabled = reducedMotion.matches;
    setEncounterFrame(0);
  }

  function renderEncounter(profile) {
    const abilities = new Map();
    const addAbility = (ability, isDefense) => {
      const name = describeAbility(ability);
      const pattern = previewAbility(ability, isDefense);
      const label = isDefense ? `Defesa · ${name}` : name;
      abilities.set(label, {
        label, pattern,
        element: ability.type || '',
        condition: ability.condition || '',
      });
    };
    for (const attack of profile?.attacks ?? []) addAbility(attack, false);
    for (const defense of profile?.defenses ?? []) addAbility(defense, true);
    for (const summon of profile?.summons ?? []) {
      const label = `Invocar ${summon.name}`;
      abilities.set(label, { label, pattern: 'summon' });
    }
    encounterOptions = [...abilities.values()];
    abilityPicker.replaceChildren(...encounterOptions.map((ability, index) => new Option(ability.label, index)));
    abilityControls.hidden = encounterOptions.length === 0;
    selectEncounterAbility();
  }

  function adviceFor(profile, summons) {
    const attacks = profile?.attacks ?? [];
    const defenses = profile?.defenses ?? [];
    const descriptors = list => list.map(ability => [ability.name, ability.type, ability.condition].join(' ')).join(' ').toLowerCase();
    const patterns = descriptors(attacks);
    const advice = [];
    if (/poison|tox/.test(patterns)) advice.push('Se aparecer veneno, tenha cura de veneno disponível, como exana pox quando liberada para seu personagem.');
    if (/paraly|paralis|speed/.test(patterns)) advice.push('Deixe a saída livre. Se ficar lento ou paralisado, recue antes de juntar outro monstro.');
    if (/manadrain|mana drain/.test(patterns)) advice.push('Mantenha mana suficiente para curar e separe uma poção para a retirada.');
    if (/lifedrain|life drain/.test(patterns)) advice.push('Observe a vida mesmo com equipamento defensivo e recue quando perder sua reserva de cura.');
    if (attacks.some(attack => attack.length > 0 || attack.directional)) advice.push('Se houver uma onda ou golpe frontal, saia da linha da frente pelo lado.');
    if (attacks.some(attack => attack.radius > 0 || attack.area)) advice.push('Espalhe a party quando aparecer um ataque em área e preserve espaço para sair.');
    if (summons.length || /summon/.test(patterns)) advice.push('Conte as criaturas chamadas pelo monstro antes de puxar outro. Abra espaço se cercarem o grupo.');
    if (attacks.some(attack => attack.range > 1) || profile?.targetDistance > 1) advice.push('Use curvas ou obstáculos para romper a linha de visão se levar golpes à distância.');
    if (/heal/.test(descriptors(defenses))) advice.push('Se o monstro se curar, concentre os ataques nele em vez de alternar alvos.');
    if (profile?.reflects?.length || profile?.heals?.length) advice.push('Confira os tipos de dano refletidos ou que curam o monstro e troque para outro tipo, se puder.');
    const weakest = (profile?.elements ?? []).filter(entry => entry.percent < 0).sort((a, b) => a.percent - b.percent)[0];
    if (weakest) advice.push(`Se tiver acesso, experimente dano do tipo ${labels(weakest.type).toLowerCase()}. O datapack indica vulnerabilidade a esse tipo.`);
    if (!advice.length) advice.push('Na primeira visita, enfrente uma criatura por vez, observe como ela ataca e teste a saída antes de avançar.');
    return advice;
  }

  function renderProfile() {
    const profile = profiles[selected];
    const locations = associatedHunts.get(selected);
    const summons = summonNames(profile);
    heading.textContent = selected;
    const appearance = Object.hasOwn(nativeMonsters, selected) ? nativeMonsters[selected] : null;
    nativePreview?.set([...(appearance?.sequences ?? []), ...(appearance?.combat ?? [])], {
      empty: `A aparência original de ${selected} não está disponível neste catálogo do cliente.`,
    });
    stats.replaceChildren();
    const statRows = [
      ['Vida', Number.isFinite(profile?.health) ? number.format(profile.health) : 'Sem dado'],
      ['Experiência base', Number.isFinite(profile?.experience) ? number.format(profile.experience) : 'Sem dado'],
      ['Onde consta', routeCount(locations.length)],
    ];
    for (const [label, value] of statRows) {
      const stat = element('div');
      stat.append(element('dt', label), element('dd', value));
      stats.append(stat);
    }
    renderEncounter(profile);
    tactics.replaceChildren(...adviceFor(profile, summons).map(tip => element('li', tip)));
    combat.replaceChildren();
    if (!profile?.source || profile.incomplete) {
      const hint = profile?.source
        ? 'O script tem campos especiais. Use a ficha como referência e observe os outros efeitos no jogo.'
        : 'A rota cita este monstro. O guia não encontrou uma ficha com habilidades confirmadas no datapack.';
      combat.append(element('p', hint, 'small'));
    }
    appendList(combat, 'Ataques e habilidades', (profile?.attacks ?? []).map(describeAbility));
    appendList(combat, 'Defesas e efeitos próprios', (profile?.defenses ?? []).map(describeAbility));
    appendList(combat, 'Criaturas que pode invocar', summons);
    const effectModifiers = profile?.elements ?? [];
    const formatModifier = ({ type, percent }) => `${labels(type)} · ${number.format(Math.abs(percent))}%`;
    appendList(combat, 'Vulnerabilidades', effectModifiers.filter(entry => entry.percent < 0).map(formatModifier));
    appendList(combat, 'Resistências', effectModifiers.filter(entry => entry.percent > 0).map(formatModifier));
    appendList(combat, 'Imunidades', (profile?.immunities ?? []).map(labels));
    appendList(combat, 'Dano refletido', (profile?.reflects ?? []).map(formatModifier));
    appendList(combat, 'Cura ao receber dano', (profile?.heals ?? []).map(formatModifier));

    const ordered = [...locations].sort((a, b) => a.minLevel - b.minLevel || collator.compare(a.name, b.name));
    routes.replaceChildren(...ordered.map(hunt => {
      const item = element('li');
      const link = element('a', '', 'bestiary-route');
      link.href = '#atlas-workbench';
      link.dataset.bestiaryHunt = hunt.id;
      const town = hunt.town || 'Cidade sem referência';
      const type = routeKinds[hunt.kind] || hunt.kind;
      const locality = [town, type];
      if (hunt.position) locality.push(`piso ${hunt.position[2]} · ${hunt.position[0]}, ${hunt.position[1]}`);
      const identity = element('span');
      identity.append(element('strong', hunt.name), element('small', locality.filter(Boolean).join(' · ')));
      link.append(identity, element('span', 'Abrir no mapa', 'bestiary-route-action'));
      item.append(link);
      return item;
    }));
  }

  function openProfile(name, focusProfile) {
    if (!associatedHunts.has(name)) return;
    selected = name;
    for (const button of host.querySelectorAll('button[data-monster]')) {
      button.setAttribute('aria-pressed', String(button.dataset.monster === selected));
    }
    renderProfile();
    if (focusProfile) {
      heading.focus({ preventScroll: true });
      heading.scrollIntoView({ block: 'nearest' });
    }
  }

  picks.append(...quickPicks.filter(name => associatedHunts.has(name)).map(name => toggleButton(name, 'bestiary-pick')));
  form.addEventListener('submit', event => {
    event.preventDefault();
    filterMatches();
  });
  query.addEventListener('input', () => {
    window.clearTimeout(searchTimer);
    searchTimer = window.setTimeout(filterMatches, 140);
  });
  abilityPicker.addEventListener('change', selectEncounterAbility);
  playAbilityButton.addEventListener('click', playEncounter);
  stepAbilityButton.addEventListener('click', () => {
    pauseEncounter();
    setEncounterFrame((encounterFrame + 1) % 4);
  });
  reducedMotion.addEventListener('change', selectEncounterAbility);
  more.addEventListener('click', () => {
    const firstNewIndex = visibleCount;
    visibleCount += pageSize;
    showMatches();
    results.querySelectorAll('button')[firstNewIndex]?.focus();
  });
  host.addEventListener('click', event => {
    const option = event.target.closest('button[data-monster]');
    if (option) openProfile(option.dataset.monster, true);
    const route = event.target.closest('a[data-bestiary-hunt]');
    if (route) {
      document.dispatchEvent(new CustomEvent('canary-guide:select-hunt', {
        detail: { id: route.dataset.bestiaryHunt },
      }));
    }
  });
  document.addEventListener('canary-guide:select-monster', event => {
    const name = nameBySearch.get(normalized(String(event.detail?.name ?? '')));
    if (name) {
      query.value = name;
      filterMatches();
      openProfile(name, false);
    }
  });

  showMatches();
  renderProfile();
})();
