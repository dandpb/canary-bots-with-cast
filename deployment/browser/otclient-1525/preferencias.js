// Only copy UI preferences from the virtual filesystem. Keep /user in memory.
const preferences = (() => {
  const dir = '/user/.otclient/';
  const prefix = 'canary.1525.v1.';
  const options = new Set(__CLIENT_OPTIONS__);
  const extra = new Set([
    'CharMiniWindows','game_interface','game_hotkeys','controls-presets',
    'controls-preset-current','containers','skills-hide','BattleList','BattleListInstances',
    'mainpanel_shrink_inventory','mainpanel_shrink_options','LastCombatControls',
    'control_buttons','ImbuementTracker','Minimap','VipList'
  ]);
  const filePattern = /^(?:config\.otml|controls\/(?:hotkeys|keybinds)\/[^.\/\\\x00-\x1f][^\/\\\x00-\x1f]*\.otml|settings\/(?:clientoptions|outfit|questtracking|[a-zA-Z0-9_-]+_containers)\.json|settings_conditions_hud\.json)$/;
  let key, last, running=false, blocked=false;
  const warning = () => {
    document.getElementById('preferences-warning').hidden=false;
  };
  function filterConfig(text) {
    let keep=false;
    return text.split('\n').filter(line=>{
      if(!/^\s/.test(line)){
        const tag=line.split(':',1)[0];
        keep=options.has(tag)||extra.has(tag)||/^(healthcircle_|top_statsbar_|BattleList_)[a-zA-Z0-9_-]+$/.test(tag);
      }
      return keep;
    }).join('\n');
  }
  // OTML and keybinding files may use legacy 8-bit strings.
  function read(name) {
    const bytes=FS.readFile(dir+name);
    let value='';
    for(let i=0;i<bytes.length;i+=8192)
      value+=String.fromCharCode(...bytes.subarray(i,i+8192));
    return name==='config.otml'?filterConfig(value):value;
  }
  function store() {
    if(!running||blocked)return;
    try {
      const files={};
      for(const folder of ['','controls/hotkeys/','controls/keybinds/','settings/']){
        if(!FS.analyzePath(dir+folder).exists)continue;
        for(const name of FS.readdir(dir+folder).sort()){
          const path=folder+name;
          if(filePattern.test(path))files[path]=read(path);
        }
      }
      if(!files['config.otml'])return;
      const next=JSON.stringify(files);
      if(next===last)return;
      if(localStorage.getItem(key)!==last){
        blocked=true;
        warning();
        return;
      }
      localStorage.setItem(key,next);
      last=next;
    }catch{warning()}
  }
  function restore(cast) {
    key=prefix+(cast?'watch':'play');
    try {
      last=localStorage.getItem(key);
      const files=JSON.parse(last||'{}');
      for(const [path,value] of Object.entries(files)){
        if(!filePattern.test(path)||typeof value!=='string')continue;
        const content=path==='config.otml'?filterConfig(value):value;
        if(path.endsWith('.json'))JSON.parse(content);
        FS.mkdirTree(dir+path.slice(0,path.lastIndexOf('/')+1));
        FS.writeFile(dir+path,Uint8Array.from(content,c=>c.charCodeAt(0)));
      }
    }catch{blocked=true;warning()}
  }
  function ready() {
    if(running)return;
    running=true;
    window.addEventListener('pagehide',store);
    document.addEventListener('visibilitychange',()=>{if(document.hidden)store()});
  }
  try{
    const fps=localStorage.getItem(prefix+'fps');
    if(fps==='30'||fps==='60')document.querySelector('input[name=fps][value="'+fps+'"]').checked=true;
  }catch{warning()}
  for(const radio of document.querySelectorAll('input[name=fps]')){
    radio.addEventListener('change',()=>{
      try{localStorage.setItem(prefix+'fps',radio.value)}catch{warning()}
    });
  }
  return {restore,ready,store};
})();
