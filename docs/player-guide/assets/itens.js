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
  const city = byId("item-city");
  const detail = byId("item-detail");
  const list = byId("item-list");
  const more = byId("item-more");
  const spriteBase = document.documentElement.dataset.itemSprites;
  const nativeItems = window.canaryGuideNativeItems;
  const iconNote = byId("item-icon-note");
  if (nativeItems && iconNote) {
    iconNote.textContent = "As imagens são os sprites do cliente 15.25. Itens sem aparência no cliente usam o ícone da categoria.";
  } else if (spriteBase && iconNote) {
    iconNote.textContent = "A edição local mostra os sprites originais da sua instalação do OTClient 15.25.";
  }
  const categoryIcons = {
    "sword weapons": "sword", "axe weapons": "axe", "club weapons": "club",
    "fist weapons": "club", "distance weapons": "bow", ammunition: "bow",
    "wand weapons": "wand", "rod weapons": "wand", shields: "shield",
    armors: "armor", helmet: "helmet", helmets: "helmet", legs: "legs",
    boots: "boots", rings: "ring", "amulets and necklaces": "charm",
    potions: "potion", containers: "bag", food: "food", tools: "tool",
    "attack runes": "rune", "healing runes": "rune", books: "book",
    spellbooks: "book", "creature products": "material", "flora and minerals": "material",
  };
  const itemIcons = { 2854: "bag", 3003: "rope", 3031: "coin", 3308: "tool", 3457: "tool" };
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
    const rect = nativeItems?.items[item.id];
    if (rect && window.canaryGuideNativeMedia) {
      const sprite = window.canaryGuideNativeMedia.crop(nativeItems, rect);
      sprite.classList.add("item-sprite");
      return sprite;
    }
    const image = node("img");
    image.className = "item-sprite";
    image.alt = "";
    image.decoding = "async";
    image.loading = "lazy";
    const icon = itemIcons[item.id] || categoryIcons[item.type] || "object";
    const illustration = `assets/item-icons/${icon}.png`;
    if (spriteBase) {
      image.addEventListener("error", () => { image.src = illustration; }, { once: true });
    }
    image.src = spriteBase ? `${spriteBase}${item.id}.png` : illustration;
    return image;
  }

  const categories = [...new Set(data.items.map((item) => item.type))];
  categories.sort((a, b) => typeName(a).localeCompare(typeName(b), "pt-BR"));
  for (const type of categories) category.add(new Option(typeName(type), type));
  const shopCities = data.shopCities ?? {};
  const cities = new Set(data.items.flatMap(item => (item.buyers ?? []).flatMap(([name]) =>
    shopCities[name.toLowerCase()] || [])));
  cities.delete(null);
  for (const region of [...cities].sort((a, b) => a.localeCompare(b, "pt-BR"))) {
    city.add(new Option(region, region));
  }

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
      const [name, price, currency] = kind === "drops" ? [sourceEntry] : sourceEntry;
      const key = name.toLowerCase();
      const locations = positions[key];
      const regions = kind === "drops" ? [] : (shopCities[key] || []);
      const entry = node("li");
      entry.append(node("strong", name));
      const unit = currency ? (data.currency?.[currency] || `moeda #${currency}`) : "gp";
      if (price) entry.append(` · ${format.format(price)} ${unit}`);
      if (locations?.length) {
        const points = node("div");
        points.className = "item-coordinates";
        for (const [index, position] of locations.entries()) {
          if (kind === "buyers" && city.value && city.value !== regions[index]) continue;
          const point = node("span");
          if (regions[index]) point.append(`Perto de ${regions[index]} · `);
          point.append(mapLink(name, position));
          points.append(point);
        }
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
    heading.append(itemSprite(item));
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
    detail.append(node("h4", "Onde vender"));
    const buyers = item.buyers?.filter(([name]) => !city.value || shopCities[name.toLowerCase()]?.includes(city.value));
    sourceList("NPCs que compram e quanto pagam", buyers, data.shops, "buyers");
    if (!buyers?.length) {
      detail.append(node("p", "Nenhum comprador encontrado nas ofertas consultadas."));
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
      button.append(itemSprite(item), label);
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
      && (!city.value || item.buyers?.some(([name]) => shopCities[name.toLowerCase()]?.includes(city.value)))
      && (!vocation.value || !item.rules || item.rules.some((rule) =>
        !rule.vocations.length || rule.vocations.some((name) => name.split(" ").at(-1).toLowerCase() === vocation.value.toLowerCase())))
    );
    status.textContent = matches.length ? `${format.format(matches.length)} itens encontrados` : "Nenhum item com esses filtros.";
    visible = batchSize;
    select(matches[0]);
    render();
  }

  form.addEventListener("submit", (event) => event.preventDefault());
  search.addEventListener("input", filter);
  for (const field of [category, vocation]) field.addEventListener("change", filter);
  source.addEventListener("change", () => {
    if (source.value !== "buyers") city.value = "";
    filter();
  });
  city.addEventListener("change", () => {
    if (city.value) source.value = "buyers";
    filter();
  });
  more.addEventListener("click", () => {
    const firstNew = visible;
    visible += batchSize;
    render();
    list.querySelectorAll("button")[firstNew]?.focus();
  });
  filter();
})();
