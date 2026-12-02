(() => {
  "use strict";

  const byId = (id) => document.getElementById(id);
  const canvas = byId("atlas-map");
  const form = byId("hunt-filters");
  const resultList = byId("hunt-results");
  if (!canvas || !form || !resultList) return;

  const mapStatus = byId("atlas-map-status");
  const data = window.canaryGuideMap;
  if (!data) {
    mapStatus.textContent = "O catálogo de caças não foi carregado.";
    byId("hunt-count").textContent = "Catálogo indisponível.";
    return;
  }

  const { bounds, floors, hunts, landmarks, towns } = data;
  const floorField = byId("atlas-floor");
  const searchField = byId("hunt-search");
  const levelField = byId("hunt-level");
  const townField = byId("hunt-town");
  const vocationField = byId("hunt-vocation");
  const kindField = byId("hunt-kind");
  const moreButton = byId("hunt-more");
  const phaseField = byId("hunt-phase");
  const playButton = byId("route-play");
  const stepButton = byId("route-step");
  const resetButton = byId("route-reset");
  const progress = byId("route-progress");
  const routeList = byId("route-list");
  const copyButton = byId("hunt-coordinate-copy");
  const copyStatus = byId("hunt-copy-status");
  const coordinateOutput = byId("hunt-coordinates");
  const quickTowns = document.querySelectorAll("[data-hunt-quick]");
  const motionPreference = window.matchMedia("(prefers-reduced-motion: reduce)");
  const context = canvas.getContext("2d");
  const imageCache = new Map();
  const collator = new Intl.Collator("pt-BR", { sensitivity: "base", numeric: true });
  const visibleMarkers = [];
  const resultBatchSize = 6;
  const zoomMin = 1;
  const zoomMax = 22;
  const focusZoom = 10;
  const overviewX = bounds.minX + bounds.width / 2;
  const overviewY = bounds.minY + bounds.height / 2;
  const suggestedHuntIds = new Map([8, 65, 77, 60].map((id, rank) => [id, rank]));
  const suggestedHuntByTown = new Map([["Dawnport", 8], ["Thais", 77], ["Venore", 65]]);
  const vocationNames = {
    Sorcerer: "Feiticeiro",
    Druid: "Druida",
    Paladin: "Paladino",
    Knight: "Cavaleiro",
  };
  const kindNames = { hunt: "Caça", quest: "Quest", traveling: "Deslocamento" };
  const actionNames = {
    node: "Ponto de passagem",
    stand: "Ponto de parada",
    rope: "Corda",
    shovel: "Pá",
    ladder: "Escada",
    hole: "Buraco",
    teleport: "Teleporte",
    door: "Porta",
    machete: "Facão",
    use_with: "Uso de item",
    levitate_up: "Levitar para cima",
    levitate_down: "Levitar para baixo",
    npc_interact: "Interação com NPC",
  };
  const camera = { x: overviewX, y: overviewY, floor: 7, zoom: zoomMin };
  const floorByNumber = new Map(floors.map(({ z, src }) => [z, src]));
  const routeById = new Map(hunts.map((hunt) => [String(hunt.id), hunt]));
  const landmarksById = new Map(landmarks.map((landmark) => [landmark.id, landmark]));
  const markersByFloor = new Map();
  const searchable = new Map();

  let matching = [];
  let visibleResultCount = resultBatchSize;
  let selected = null;
  let focusedLandmark = null;
  let phasePoints = [];
  let routeIndex = -1;
  let playbackTimer = 0;
  let filterTimer = 0;
  let readyToDraw = false;
  let frame = 0;
  let drag = null;

  function normalized(value) {
    return value.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLocaleLowerCase("pt-BR");
  }

  function coordinateText(position) {
    return position ? position.join(", ") : "Sem coordenada no catálogo";
  }

  function actionText(point) {
    const action = actionNames[point.action] || point.action;
    return point.label ? `${action} (${point.label})` : action;
  }

  function setStatus() {
    if (!context) {
      mapStatus.textContent = "Seu navegador não exibiu o mapa. A lista e as coordenadas continuam disponíveis.";
      return;
    }
    const floorImage = imageCache.get(camera.floor);
    const location = focusedLandmark
      ? `${focusedLandmark.name} · ${coordinateText(focusedLandmark.position)}`
      : `Centro ${Math.round(camera.x)}, ${Math.round(camera.y)} · zoom ×${camera.zoom.toFixed(1)}`;
    const suffix = floorImage?.failed ? " · imagem do piso indisponível" : "";
    const status = `Piso ${camera.floor} · ${location}${suffix}`;
    if (mapStatus.textContent !== status) mapStatus.textContent = status;
  }

  function updateMapControls() {
    floorField.value = String(camera.floor);
    document.querySelectorAll("[data-map-command='zoom-out']").forEach((button) => {
      button.disabled = camera.zoom <= zoomMin;
    });
    document.querySelectorAll("[data-map-command='zoom-in']").forEach((button) => {
      button.disabled = camera.zoom >= zoomMax;
    });
  }

  function imageForFloor(floor) {
    if (imageCache.has(floor)) return imageCache.get(floor);
    const image = new Image();
    const entry = { image, loaded: false, failed: false };
    imageCache.set(floor, entry);
    image.addEventListener("load", () => {
      entry.loaded = true;
      if (floor === camera.floor) queueDraw();
    }, { once: true });
    image.addEventListener("error", () => {
      entry.failed = true;
      if (floor === camera.floor) {
        setStatus();
        queueDraw();
      }
    }, { once: true });
    const source = floorByNumber.get(floor);
    if (source) image.src = source;
    else entry.failed = true;
    return entry;
  }

  function viewport(width = canvas.clientWidth, height = canvas.clientHeight) {
    const scale = Math.min(width / bounds.width, height / bounds.height) * camera.zoom;
    return { width, height, scale };
  }

  function queueDraw() {
    if (!frame && readyToDraw && context) frame = window.requestAnimationFrame(draw);
  }

  function applyCamera({ x = camera.x, y = camera.y, floor = camera.floor, zoom = camera.zoom }, announce = true) {
    camera.x = Math.min(bounds.maxX, Math.max(bounds.minX, x));
    camera.y = Math.min(bounds.maxY, Math.max(bounds.minY, y));
    camera.floor = floor;
    camera.zoom = Math.min(zoomMax, Math.max(zoomMin, zoom));
    updateMapControls();
    if (announce) setStatus();
    queueDraw();
  }

  function focusPosition(position, zoom = Math.max(camera.zoom, focusZoom), announce = true) {
    if (position) {
      const [x, y, floor] = position;
      applyCamera({ x, y, floor, zoom }, announce);
    }
  }

  function showOverview() {
    focusedLandmark = null;
    applyCamera({ x: overviewX, y: overviewY, zoom: zoomMin });
  }

  function showStartingArea() {
    focusedLandmark = null;
    const thais = towns.find(({ name }) => name === "Thais");
    if (!thais?.position) {
      applyCamera({ x: overviewX, y: overviewY, floor: 7, zoom: zoomMin });
      return;
    }
    const [x, y] = thais.position;
    applyCamera({ x: x + 120, y: y - 160, floor: 7, zoom: 3.2 });
  }

  function panBy(dx, dy, announce = true) {
    const { scale } = viewport();
    if (!scale) return;
    focusedLandmark = null;
    applyCamera({ x: camera.x + dx / scale, y: camera.y + dy / scale }, announce);
  }

  function draw() {
    frame = 0;
    const { width, height, scale } = viewport();
    if (!width || !height) return;
    const density = Math.min(window.devicePixelRatio || 1, 2);
    const pixelWidth = Math.round(width * density);
    const pixelHeight = Math.round(height * density);
    if (canvas.width !== pixelWidth || canvas.height !== pixelHeight) {
      canvas.width = pixelWidth;
      canvas.height = pixelHeight;
    }
    context.setTransform(pixelWidth / width, 0, 0, pixelHeight / height, 0, 0);
    context.fillStyle = "#17291f";
    context.fillRect(0, 0, width, height);
    visibleMarkers.length = 0;

    const screen = (position) => [
      (position[0] - camera.x) * scale + width / 2,
      (position[1] - camera.y) * scale + height / 2,
    ];
    const onScreen = ([x, y]) => x >= -16 && x <= width + 16 && y >= -16 && y <= height + 16;
    const tileImage = imageForFloor(camera.floor);
    if (tileImage.loaded) {
      const [left, top] = screen([bounds.minX, bounds.minY]);
      context.imageSmoothingEnabled = false;
      context.drawImage(tileImage.image, left, top, bounds.width * scale, bounds.height * scale);
    } else {
      context.fillStyle = "#efe5d2";
      context.font = "12px system-ui, sans-serif";
      context.fillText(tileImage.failed ? "Imagem do piso indisponível" : "Carregando o mapa…", 12, 22);
    }

    // These are sampled bot waypoints. Break at floor changes, teleports and gaps
    // so a line never implies a single continuous path across those transitions.
    const lines = new Path2D();
    for (let index = 1; index < phasePoints.length; index += 1) {
      const previous = phasePoints[index - 1];
      const current = phasePoints[index];
      const [x1, y1, floor1] = previous.position;
      const [x2, y2, floor2] = current.position;
      if (floor1 !== camera.floor || floor2 !== camera.floor ||
          previous.action === "teleport" || current.action === "teleport" ||
          Math.hypot(x2 - x1, y2 - y1) > 48) continue;
      lines.moveTo(...screen(previous.position));
      lines.lineTo(...screen(current.position));
    }
    context.lineJoin = "round";
    context.lineCap = "round";
    context.strokeStyle = "#17291f";
    context.lineWidth = 5;
    context.stroke(lines);
    context.strokeStyle = "#f1be70";
    context.lineWidth = 2.5;
    context.stroke(lines);

    function point(x, y, radius, color, border = "#15251b") {
      context.beginPath();
      context.arc(x, y, radius, 0, Math.PI * 2);
      context.lineWidth = 1.5;
      context.strokeStyle = border;
      context.fillStyle = color;
      context.fill();
      context.stroke();
    }

    function caption(text, x, y) {
      context.font = "600 11px system-ui, sans-serif";
      context.lineWidth = 3;
      context.strokeStyle = "#17291f";
      context.fillStyle = "#f7efde";
      context.strokeText(text, x, y);
      context.fillText(text, x, y);
    }

    const floorLandmarks = markersByFloor.get(camera.floor) || [];
    const visibleLandmarks = focusedLandmark?.position[2] === camera.floor && !floorLandmarks.includes(focusedLandmark)
      ? [...floorLandmarks, focusedLandmark] : floorLandmarks;
    for (const landmark of visibleLandmarks) {
      if (!landmark.isTown && camera.zoom < 7 && focusedLandmark !== landmark) continue;
      const position = screen(landmark.position);
      if (!onScreen(position)) continue;
      const [x, y] = position;
      const active = landmark === focusedLandmark;
      point(x, y, active ? 7 : 3.5, active ? "#b9f1cf" : "#f0e9d9");
      if (active || (landmark.isTown && camera.zoom >= 1.8)) caption(landmark.name, x + 9, y - 7);
      visibleMarkers.push({ x, y, landmark });
    }

    for (const hunt of matching) {
      if (hunt === selected || hunt.position?.[2] !== camera.floor) continue;
      const position = screen(hunt.position);
      if (!onScreen(position)) continue;
      const [x, y] = position;
      point(x, y, 4, "#efb65f");
      visibleMarkers.push({ x, y, hunt });
    }
    if (selected?.position?.[2] === camera.floor) {
      const [x, y] = screen(selected.position);
      point(x, y, 8, "#efb65f");
      if (camera.zoom >= 3 && routeIndex < 0) caption(selected.name, x + 12, y - 10);
    }
    for (const step of phasePoints) {
      if (step.position[2] !== camera.floor || step.action === "node" || step.action === "stand") continue;
      const position = screen(step.position);
      if (onScreen(position)) point(...position, 3, "#fae2af");
    }
    const current = phasePoints[routeIndex];
    if (current?.position[2] === camera.floor) {
      const [x, y] = screen(current.position);
      point(x, y, 9, "#b9f1cf", "#16382b");
      point(x, y, 2.5, "#16382b");
    }
  }

  function resultItem(hunt) {
    const item = document.createElement("li");
    const button = document.createElement("button");
    const title = document.createElement("strong");
    const info = document.createElement("small");
    button.type = "button";
    button.className = "hunt-row";
    button.dataset.huntRow = String(hunt.id);
    button.setAttribute("aria-pressed", String(hunt === selected));
    button.setAttribute("aria-controls", "hunt-detail");
    title.textContent = hunt.name;
    info.textContent = `${hunt.town || "Cidade não informada"} · nível ${hunt.minLevel}–${hunt.maxLevel} · ${kindNames[hunt.kind] || hunt.kind}`;
    button.append(title, info);
    item.append(button);
    return item;
  }

  function renderResults() {
    const items = matching.slice(0, visibleResultCount).map(resultItem);
    if (!items.length) {
      const empty = document.createElement("li");
      empty.className = "hunt-empty";
      empty.textContent = "Tente outro nome ou retire um filtro.";
      items.push(empty);
    }
    resultList.replaceChildren(...items);
    const count = matching.length;
    const countOutput = byId("hunt-count");
    const countMessage = `${count} ${count === 1 ? "rota encontrada" : "rotas encontradas"}`;
    if (countOutput.textContent !== countMessage) countOutput.textContent = countMessage;
    if (moreButton) moreButton.hidden = count <= visibleResultCount;
  }

  function updateSelectionRows() {
    for (const button of resultList.querySelectorAll("[data-hunt-row]")) {
      button.setAttribute("aria-pressed", String(button.dataset.huntRow === String(selected?.id)));
    }
  }

  function renderRouteList() {
    if (!routeList) return;
    // Keep a compact, ordered text view near the current waypoint so the canvas
    // also has a useful equivalent for screen readers.
    const first = Math.min(Math.max(routeIndex - 2, 0), Math.max(phasePoints.length - 6, 0));
    routeList.start = first + 1;
    routeList.replaceChildren(...phasePoints.slice(first, first + 6).map((point, index) => {
      const item = document.createElement("li");
      item.textContent = `${actionText(point)} · ${coordinateText(point.position)}`;
      if (first + index === routeIndex) item.setAttribute("aria-current", "step");
      return item;
    }));
  }

  function updatePlayback() {
    const current = phasePoints[routeIndex];
    const atEnd = phasePoints.length > 0 && routeIndex === phasePoints.length - 1;
    const playing = Boolean(playbackTimer);
    playButton.textContent = playing ? "Pausar" : atEnd ? "Reproduzir de novo" : "Animar rota";
    playButton.disabled = motionPreference.matches || phasePoints.length === 0;
    stepButton.disabled = phasePoints.length === 0;
    stepButton.setAttribute("aria-disabled", String(atEnd || stepButton.disabled));
    resetButton.disabled = phasePoints.length === 0;
    progress.setAttribute("aria-live", playing ? "off" : "polite");
    let message = selected ? "Etapa sem pontos cadastrados." : "Selecione uma rota para animar o trajeto.";
    if (current) message = `Ponto ${routeIndex + 1} de ${phasePoints.length}${atEnd ? " · fim da etapa" : ""}.`;
    else if (phasePoints.length) message = `${phasePoints.length} ${phasePoints.length === 1 ? "ponto nesta etapa" : "pontos nesta etapa"}.`;
    progress.textContent = motionPreference.matches && phasePoints.length
      ? `${message} Use “Avançar ponto” para avançar manualmente.`
      : message;
    byId("route-position").textContent = current
      ? `${actionText(current)} · ${coordinateText(current.position)}`
      : phasePoints[0] ? `Início da etapa · ${coordinateText(phasePoints[0].position)}` : "";
    renderRouteList();
  }

  function pausePlayback() {
    if (!playbackTimer) return;
    window.clearInterval(playbackTimer);
    playbackTimer = 0;
    updatePlayback();
    setStatus();
  }

  function readPhase(shouldFocus) {
    pausePlayback();
    phasePoints = selected?.route.filter((point) => point.phase === phaseField.value) || [];
    routeIndex = -1;
    updatePlayback();
    if (shouldFocus) focusPosition(phasePoints[0]?.position || selected?.position);
    queueDraw();
  }

  function renderHuntTargets(hunt) {
    const output = byId("hunt-targets");
    const aliases = window.canaryGuideMonsterTargets;
    const targets = new Map();
    for (const raw of hunt?.targets || []) {
      const names = aliases?.[raw];
      if (names === undefined) targets.set(raw, false);
      else for (const name of names) targets.set(name, true);
    }
    output.replaceChildren();
    if (!targets.size) {
      output.textContent = "Sem alvos específicos listados.";
      return;
    }
    for (const [name, hasProfile] of targets) {
      if (output.hasChildNodes()) output.append(", ");
      if (!hasProfile) {
        output.append(name);
        continue;
      }
      const link = document.createElement("a");
      link.href = "#monstros";
      link.textContent = name;
      link.addEventListener("click", () => {
        document.dispatchEvent(new CustomEvent("canary-guide:select-monster", { detail: { name } }));
      });
      output.append(link);
    }
  }

  function selectHunt(hunt) {
    selected = hunt;
    focusedLandmark = null;
    copyStatus.textContent = "";
    byId("hunt-name").textContent = hunt?.name || "Selecione uma caça";
    byId("hunt-summary").textContent = hunt
      ? `${hunt.town || "Cidade não informada"} · ${kindNames[hunt.kind] || hunt.kind} · nível ${hunt.minLevel}–${hunt.maxLevel} · ${hunt.vocations.map((vocation) => vocationNames[vocation] || vocation).join(", ") || "vocações não informadas"}`
      : "Escolha uma rota da lista para ver a posição e os alvos registrados.";
    renderHuntTargets(hunt);
    coordinateOutput.textContent = hunt?.position ? coordinateText(hunt.position) : "—";
    const routeNote = byId("hunt-route-note");
    if (!hunt) routeNote.textContent = "";
    else routeNote.textContent = hunt.route.length
      ? "Pontos de referência dos bots. Confirme passagens, ferramentas e acesso no jogo."
      : "Nenhum trajeto disponível para esta seleção.";
    if (copyButton) copyButton.disabled = !hunt?.position;
    for (const option of phaseField.options) {
      option.disabled = !hunt?.route.some((point) => point.phase === option.value);
    }
    phaseField.disabled = !hunt?.route.length;
    if (hunt) {
      const preferred = [...phaseField.options].find((option) => option.value === "hunt_patrol" && !option.disabled);
      const fallback = [...phaseField.options].find((option) => !option.disabled);
      if (preferred || fallback) phaseField.value = (preferred || fallback).value;
      focusPosition(hunt.position, focusZoom);
    }
    updateSelectionRows();
    readPhase(false);
  }

  function getFilteredHunts() {
    const search = normalized(searchField.value).trim();
    const query = search.split(/\s+/u).filter(Boolean);
    const routeId = /^#?\d+$/u.test(search) ? Number(search.replace("#", "")) : null;
    const level = levelField.valueAsNumber;
    const town = townField.value;
    const vocation = vocationField.value;
    const kind = kindField.value;
    const showSuggestions = !search && !Number.isFinite(level) && !town && !vocation && !kind;
    const priority = (hunt) => suggestedHuntIds.get(hunt.id) ?? suggestedHuntIds.size;
    return hunts.filter((hunt) =>
      (!Number.isFinite(level) || (hunt.minLevel <= level && hunt.maxLevel >= level)) &&
      (!town || hunt.town === town) &&
      (!vocation || hunt.vocations.includes(vocation)) &&
      (!kind || hunt.kind === kind) &&
      (routeId === null ? query.every((term) => searchable.get(hunt.id).includes(term)) : routeId === hunt.id)
    ).sort((left, right) =>
      (showSuggestions ? priority(left) - priority(right) : 0) ||
      left.minLevel - right.minLevel || collator.compare(left.name, right.name) || left.id - right.id
    );
  }

  function applyFilters(preferredId, pickFirst = false) {
    window.clearTimeout(filterTimer);
    matching = getFilteredHunts();
    visibleResultCount = resultBatchSize;
    const preferred = matching.find((hunt) => hunt.id === preferredId);
    if (preferred) selectHunt(preferred);
    else if (pickFirst) selectHunt(matching[0] || null);
    else if (selected && !matching.includes(selected)) selectHunt(null);
    renderResults();
    for (const button of quickTowns) {
      button.setAttribute("aria-pressed", String(button.dataset.huntQuick === townField.value));
    }
    queueDraw();
  }

  function stepRoute() {
    if (routeIndex + 1 >= phasePoints.length) return;
    routeIndex += 1;
    focusedLandmark = null;
    focusPosition(phasePoints[routeIndex].position, Math.max(camera.zoom, focusZoom), !playbackTimer);
    if (routeIndex === phasePoints.length - 1 && playbackTimer) pausePlayback();
    else updatePlayback();
  }

  function togglePlayback() {
    if (playbackTimer) {
      pausePlayback();
      return;
    }
    if (motionPreference.matches || !phasePoints.length) return;
    if (routeIndex === phasePoints.length - 1) routeIndex = -1;
    const interval = Math.max(45, Math.min(230, 20000 / phasePoints.length));
    playbackTimer = window.setInterval(stepRoute, interval);
    stepRoute();
  }

  function pointerEnded(event) {
    if (event.pointerId !== drag?.id) return;
    const moved = drag.moved;
    drag = null;
    canvas.classList.remove("is-dragging");
    if (event.type !== "pointerup") return;
    setStatus();
    if (moved) return;
    const rect = canvas.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const y = event.clientY - rect.top;
    let nearest = null;
    let distance = 14;
    for (const marker of visibleMarkers) {
      const nextDistance = Math.hypot(x - marker.x, y - marker.y);
      if (nextDistance < distance) {
        nearest = marker;
        distance = nextDistance;
      }
    }
    if (nearest?.hunt) selectHunt(nearest.hunt);
    else if (nearest?.landmark) {
      pausePlayback();
      focusedLandmark = nearest.landmark;
      focusPosition(nearest.landmark.position);
    }
  }

  for (const hunt of hunts) {
    searchable.set(hunt.id, normalized([hunt.name, hunt.town, ...hunt.targets].join(" ")));
  }
  for (const marker of [...towns.map((town) => ({ ...town, isTown: true })), ...landmarks]) {
    if (!marker.position) continue;
    const floor = marker.position[2];
    if (!markersByFloor.has(floor)) markersByFloor.set(floor, []);
    markersByFloor.get(floor).push(marker);
  }
  floorField.replaceChildren(...floors.map(({ z }) =>
    new Option(z === 7 ? "Piso 7 · superfície" : `Piso ${z}`, z)
  ));
  const townNames = [...new Set(hunts.map((hunt) => hunt.town).filter(Boolean))].sort(collator.compare);
  const presentTownValues = new Set([...townField.options].map((option) => option.value));
  for (const name of townNames) {
    if (!presentTownValues.has(name)) townField.add(new Option(name, name));
  }

  searchField.addEventListener("input", () => {
    window.clearTimeout(filterTimer);
    filterTimer = window.setTimeout(applyFilters, 180);
  });
  levelField.addEventListener("input", () => {
    window.clearTimeout(filterTimer);
    filterTimer = window.setTimeout(applyFilters, 180);
  });
  form.addEventListener("change", () => applyFilters());
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    applyFilters();
  });
  form.addEventListener("reset", () => {
    window.setTimeout(() => {
      selectHunt(null);
      applyFilters();
      showStartingArea();
    }, 0);
  });
  for (const button of quickTowns) {
    button.addEventListener("click", () => {
      townField.value = button.dataset.huntQuick;
      searchField.value = "";
      levelField.value = "";
      vocationField.value = "";
      kindField.value = "";
      applyFilters(suggestedHuntByTown.get(townField.value), true);
      if (!matching.length) {
        const town = towns.find(({ name }) => name === button.dataset.huntQuick);
        if (town) focusPosition(town.position, focusZoom);
      }
    });
  }

  moreButton?.addEventListener("click", () => {
    const firstNew = visibleResultCount;
    visibleResultCount += resultBatchSize;
    renderResults();
    resultList.querySelectorAll("[data-hunt-row]")[firstNew]?.focus();
  });
  resultList.addEventListener("click", (event) => {
    const button = event.target.closest("[data-hunt-row]");
    if (button) selectHunt(routeById.get(button.dataset.huntRow));
  });
  function openHunt(id) {
    const hunt = routeById.get(String(id));
    if (!hunt) return;
    searchField.value = `#${hunt.id}`;
    levelField.value = "";
    townField.value = "";
    vocationField.value = "";
    kindField.value = "";
    applyFilters(hunt.id, true);
  }

  for (const button of document.querySelectorAll("[data-hunt-id]")) {
    button.addEventListener("click", () => openHunt(button.dataset.huntId));
  }
  document.addEventListener("canary-guide:select-hunt", (event) => openHunt(event.detail?.id));
  document.addEventListener("canary-guide:focus-position", (event) => {
    const { name, position } = event.detail;
    pausePlayback();
    focusedLandmark = { name, position };
    focusPosition(position, focusZoom);
  });

  for (const button of document.querySelectorAll("[data-map-landmark]")) {
    const landmark = landmarksById.get(button.dataset.mapLandmark);
    if (!landmark) continue;
    button.addEventListener("click", () => {
      pausePlayback();
      focusedLandmark = landmark;
      focusPosition(landmark.position, focusZoom);
    });
  }
  floorField.addEventListener("change", () => {
    pausePlayback();
    focusedLandmark = null;
    applyCamera({ floor: Number(floorField.value) });
  });
  for (const button of document.querySelectorAll("[data-map-command]")) {
    button.addEventListener("click", () => {
      pausePlayback();
      const command = button.dataset.mapCommand;
      if (command === "overview") showOverview();
      else applyCamera({ zoom: camera.zoom * (command === "zoom-in" ? 1.4 : 1 / 1.4) });
    });
  }
  canvas.addEventListener("keydown", (event) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const panning = { ArrowUp: [0, -48], ArrowDown: [0, 48], ArrowLeft: [-48, 0], ArrowRight: [48, 0] };
    if (!panning[event.key] && !["+", "=", "-", "−", "Home"].includes(event.key)) return;
    pausePlayback();
    if (panning[event.key]) panBy(...panning[event.key]);
    else if (event.key === "+" || event.key === "=") applyCamera({ zoom: camera.zoom * 1.4 });
    else if (event.key === "-" || event.key === "−") applyCamera({ zoom: camera.zoom / 1.4 });
    else if (event.key === "Home") showOverview();
    event.preventDefault();
  });
  canvas.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary || event.button !== 0) return;
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY, moved: false };
    canvas.setPointerCapture(event.pointerId);
  });
  canvas.addEventListener("pointermove", (event) => {
    if (event.pointerId !== drag?.id) return;
    const dx = drag.x - event.clientX;
    const dy = drag.y - event.clientY;
    if (!drag.moved && Math.hypot(dx, dy) < 5) return;
    if (!drag.moved) pausePlayback();
    drag.x = event.clientX;
    drag.y = event.clientY;
    drag.moved = true;
    canvas.classList.add("is-dragging");
    panBy(dx, dy, false);
  });
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
    canvas.addEventListener(type, pointerEnded);
  }

  phaseField.addEventListener("change", () => {
    focusedLandmark = null;
    readPhase(true);
  });
  playButton.addEventListener("click", togglePlayback);
  stepButton.addEventListener("click", () => {
    pausePlayback();
    stepRoute();
  });
  resetButton.addEventListener("click", () => readPhase(true));
  motionPreference.addEventListener("change", () => {
    if (motionPreference.matches) pausePlayback();
    updatePlayback();
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) pausePlayback();
  });
  copyButton?.addEventListener("click", async () => {
    if (!selected?.position) return;
    try {
      await navigator.clipboard.writeText(coordinateText(selected.position));
      copyStatus.textContent = "Coordenadas copiadas.";
    } catch {
      const selection = window.getSelection();
      const range = document.createRange();
      range.selectNodeContents(coordinateOutput);
      selection.removeAllRanges();
      selection.addRange(range);
      copyStatus.textContent = "Coordenadas selecionadas. Use o comando de copiar do navegador.";
    }
  });

  readyToDraw = true;
  new ResizeObserver(queueDraw).observe(canvas);
  selectHunt(null);
  applyFilters();
  showStartingArea();
})();
