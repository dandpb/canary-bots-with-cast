(() => {
  "use strict";

  const byId = (id) => document.getElementById(id);
  const form = byId("item-filters");
  if (!form) return;
  const status = byId("item-status");
  const data = window.CanaryItemCatalog;
  if (!data) {
    status.textContent = "Catálogo de itens indisponível.";
    return;
  }

  const types = {
    ammunition: "Munição", "amulets and necklaces": "Amuletos e colares",
    armors: "Armaduras", boots: "Botas", helmet: "Capacetes", helmets: "Capacetes",
    legs: "Calças", rings: "Anéis", shields: "Escudos", spellbooks: "Livros de magia",
    containers: "Recipientes", food: "Comida", potions: "Poções", outros: "Outros",
    "axe weapons": "Machados", "club weapons": "Clavas", "sword weapons": "Espadas",
    "fist weapons": "Armas de punho", "distance weapons": "Armas à distância",
    "wand weapons": "Varinhas", "rod weapons": "Bastões", tools: "Ferramentas",
    "healing runes": "Runas de cura", "attack runes": "Runas de ataque",
    "creature products": "Produtos de criaturas",
  };
  const stats = {
    attack: "Ataque", defense: "Defesa", extradef: "Defesa extra", armor: "Armadura",
    weight: "Peso", range: "Alcance", shootrange: "Alcance de tiro", hitchance: "Chance de acerto",
    speed: "Velocidade", containersize: "Capacidade", charges: "Cargas", duration: "Duração",
    magiclevelpoints: "Bônus de nível mágico", health: "Vida restaurada", mana: "Mana restaurada",
    slottype: "Posição do equipamento", slot: "Posição do equipamento", weapontype: "Tipo de arma",
    imbuementslot: "Espaços de imbuement", classification: "Classificação",
  };
  const elements = {
    physical: "Físico", fire: "Fogo", ice: "Gelo", earth: "Terra", energy: "Energia",
    holy: "Sagrado", death: "Morte", all: "Todos", lifedrain: "Dreno de vida",
    manadrain: "Dreno de mana", poison: "Veneno",
  };
  const descriptions = {
    2854: "Mochila para organizar suprimentos e guardar o saque da caça.",
    3003: "Use em pontos de corda para subir de piso.",
    3031: "Moeda usada para pagar compras, serviços e viagens.",
    3308: "Corta a vegetação removível que bloqueia certas passagens.",
    3457: "Abre buracos e passagens escaváveis.",
  };
  const format = new Intl.NumberFormat("pt-BR");
  const typeName = (type) => types[type] || type.replaceAll("_", " ");
  const search = byId("item-search");
  const category = byId("item-type");
  const vocation = byId("item-vocation");
  const source = byId("item-source");
  const detail = byId("item-detail");
  const list = byId("item-list");
  const more = byId("item-more");
  let spriteBase = document.documentElement.dataset.itemSprites;
  const localGuide = "http://127.0.0.1:8765/docs/player-guide/";
  const isHostedGuide = location.origin === "https://guia-canary.dandpb.chatgpt.site";
  const batchSize = 24;
  let visible = batchSize;
  let matches = [];
  let current;

  function node(tag, text) {
    const result = document.createElement(tag);
    if (text !== undefined) result.textContent = text;
    return result;
  }

  function itemSprite(item) {
    const image = node("img");
    image.className = "item-sprite";
    image.alt = "";
    image.decoding = "async";
    image.loading = "lazy";
    if (isHostedGuide) image.crossOrigin = "anonymous";
    image.addEventListener("error", () => { image.hidden = true; }, { once: true });
    image.src = `${spriteBase}${item.id}.png`;
    return image;
  }

  const categories = [...new Set(data.items.map((item) => item.type))];
  categories.sort((a, b) => typeName(a).localeCompare(typeName(b), "pt-BR"));
  for (const type of categories) category.add(new Option(typeName(type), type));

  function statText(key, value) {
    if (key === "weight") return [stats[key], `${format.format(Number(value) / 100)} oz`];
    if (key.startsWith("absorbpercent") || key.startsWith("fieldabsorbpercent")) {
      const field = key.startsWith("field");
      const element = key.replace(/^(field)?absorbpercent/, "");
      return [`${field ? "Proteção contra campos" : "Proteção"} · ${elements[element] || element}`, `${value}%`];
    }
    if (key.startsWith("element") && elements[key.slice(7)]) {
      return [`Dano elemental · ${elements[key.slice(7)]}`, value];
    }
    return [stats[key] || key, value];
  }

  function mapLink(name, position) {
    const coordinates = position.join(", ");
    const map = window.canaryGuideMap;
    const [x, y] = position;
    if (!map || x < map.bounds.minX || x > map.bounds.maxX || y < map.bounds.minY || y > map.bounds.maxY) {
      return node("code", coordinates);
    }
    const link = node("a", coordinates);
    link.href = "#atlas-workbench";
    link.setAttribute("aria-label", `Localizar ${name} no atlas em ${coordinates}`);
    link.addEventListener("click", () => {
      document.dispatchEvent(new CustomEvent("canary-guide:focus-position", { detail: { name, position } }));
    });
    return link;
  }

  function sourceList(title, sources, positions, kind) {
    if (!sources?.length) return;
    const section = node("details");
    section.open = sources.length <= 12;
    section.append(node("summary", `${title} (${format.format(sources.length)})`));
    const entries = node("ul");
    for (const sourceEntry of sources) {
      const [name, price] = kind === "shops" ? sourceEntry : [sourceEntry];
      const locations = positions[name.toLowerCase()];
      const entry = node("li");
      entry.append(node("strong", name));
      if (price) entry.append(` · ${format.format(price)} gp`);
      if (locations?.length) {
        const points = node("div");
        points.className = "item-coordinates";
        for (const position of locations) points.append(mapLink(name, position));
        entry.append(points);
      } else {
        entry.append(node("small", "Spawn fixo sem coordenadas confirmadas."));
      }
      entries.append(entry);
    }
    section.append(entries);
    detail.append(section);
  }

  function show(item) {
    detail.replaceChildren();
    if (!item) return;
    const type = typeName(item.type);
    detail.append(node("p", `ID ${item.id} · ${type}`));
    const heading = node("div");
    heading.className = "item-heading";
    if (spriteBase) heading.append(itemSprite(item));
    heading.append(node("h3", item.name));
    detail.append(heading);
    const attributes = Object.entries(item.stats || {});
    const keys = new Map(attributes);
    const roles = [];
    if (keys.has("attack")) roles.push(`ataque ${keys.get("attack")}`);
    if (keys.has("defense")) roles.push(`defesa ${keys.get("defense")}`);
    if (keys.has("armor")) roles.push(`armadura ${keys.get("armor")}`);
    if (keys.has("health")) roles.push("restaura vida");
    if (keys.has("mana")) roles.push("restaura mana");
    if (keys.has("containersize")) roles.push(`guarda até ${keys.get("containersize")} itens`);
    const description = roles.length ? roles.join(" · ") : item.gear ? "Equipamento" : `Item da categoria ${type.toLowerCase()}`;
    detail.append(node("p", descriptions[item.id] || description[0].toUpperCase() + description.slice(1) + "."));

    detail.append(node("h4", "Vocações e requisitos"));
    if (item.rules?.length) {
      const rules = node("ul");
      for (const rule of item.rules) {
        const parts = [rule.vocations.join(", ") || "Todas as vocações"];
        if (rule.level) parts.push(`nível ${rule.level}+`);
        if (rule.magic) parts.push(`nível mágico ${rule.magic}+`);
        if (rule.penalty) parts.push("uso fora do requisito com penalidade");
        rules.append(node("li", parts.join(" · ")));
      }
      detail.append(rules);
    } else {
      detail.append(node("p", "Sem requisito de vocação identificado nas definições consultadas."));
    }

    detail.append(node("h4", "Atributos"));
    if (attributes.length) {
      const table = node("dl");
      for (const [key, value] of attributes) {
        const [label, rendered] = statText(key, value);
        table.append(node("dt", label), node("dd", rendered));
      }
      detail.append(table);
    } else {
      detail.append(node("p", "Sem atributos de jogo registrados no catálogo."));
    }

    detail.append(node("h4", "Onde encontrar"));
    sourceList("Comprar de NPCs", item.shops, data.shops, "shops");
    sourceList("Saque de criaturas", item.drops, data.drops, "drops");
    if (!item.shops && !item.drops) {
      detail.append(node("p", "Fonte de obtenção não identificada nas listas de comércio e saque consultadas."));
    }
  }

  function select(item, focus = false) {
    current = item;
    for (const button of list.querySelectorAll("button")) {
      button.setAttribute("aria-pressed", String(Number(button.dataset.item) === item?.id));
    }
    show(item);
    if (focus) {
      const heading = detail.querySelector("h3");
      heading.tabIndex = -1;
      heading.focus();
      heading.scrollIntoView({ block: "nearest" });
    }
  }

  function render() {
    list.replaceChildren();
    for (const item of matches.slice(0, visible)) {
      const entry = node("li");
      const button = node("button");
      button.type = "button";
      button.dataset.item = item.id;
      button.setAttribute("aria-controls", "item-detail");
      button.setAttribute("aria-pressed", String(current?.id === item.id));
      const label = node("span", item.name);
      label.append(node("small", `${typeName(item.type)} · ID ${item.id}`));
      if (spriteBase) button.append(itemSprite(item));
      button.append(label);
      button.addEventListener("click", () => select(item, true));
      entry.append(button);
      list.append(entry);
    }
    more.hidden = matches.length <= visible;
  }

  function filter() {
    const query = search.value.trim().toLowerCase().replace(/^#/, "");
    const exactId = /^\d+$/.test(query);
    matches = data.items.filter((item) =>
      (!query || (exactId ? item.id === Number(query) : item.name.toLowerCase().includes(query)))
      && (!category.value || (category.value === "gear" ? item.gear : item.type === category.value))
      && (!source.value || item[source.value]?.length)
      && (!vocation.value || !item.rules || item.rules.some((rule) =>
        !rule.vocations.length || rule.vocations.some((name) => name.split(" ").at(-1).toLowerCase() === vocation.value.toLowerCase())))
    );
    status.textContent = matches.length ? `${format.format(matches.length)} itens encontrados` : "Nenhum item com esses filtros.";
    visible = batchSize;
    select(matches[0]);
    render();
  }

  form.addEventListener("submit", (event) => event.preventDefault());
  if (isHostedGuide) {
    const panel = node("div");
    panel.className = "item-local-sprites";
    const button = node("button", "Mostrar sprites do meu OTClient");
    button.type = "button";
    const feedback = node("span");
    feedback.setAttribute("role", "status");
    const link = node("a", "Abrir guia local");
    link.href = localGuide + "index.html#itens";
    link.hidden = true;
    panel.append(button, feedback, link);
    form.after(panel);
    button.addEventListener("click", async () => {
      button.disabled = true;
      link.hidden = true;
      feedback.textContent = "Conectando ao OTClient local…";
      const endpoint = localGuide + "item-sprites/";
      try {
        const response = await fetch(endpoint + "ready", {
          credentials: "omit", cache: "no-store", signal: AbortSignal.timeout(20000),
        });
        if (response.status !== 204) throw new Error("Sprite server unavailable");
        spriteBase = endpoint;
        render();
        show(current);
        button.hidden = true;
        feedback.textContent = "Sprites do OTClient local ativos.";
      } catch {
        feedback.textContent = "Inicie o guia local e permita acesso à rede local se o navegador pedir.";
        button.disabled = false;
        link.hidden = false;
      }
    });
  }
  search.addEventListener("input", filter);
  for (const field of [category, vocation, source]) field.addEventListener("change", filter);
  more.addEventListener("click", () => {
    const firstNew = visible;
    visible += batchSize;
    render();
    list.querySelectorAll("button")[firstNew]?.focus();
  });
  filter();
})();
