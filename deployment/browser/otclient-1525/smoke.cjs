const assert=require('node:assert/strict');
const {chromium} = require('playwright-core');
const port = process.argv.includes('--piloto') ? 18726 : 18725;
(async()=>{
 const browser=await chromium.launch({headless:true,channel:'chromium',args:['--enable-gpu']});
 try{
 const page=await browser.newPage({viewport:{width:1366,height:768},locale:'pt-BR'});
 const errors=[];
 page.on('pageerror',e=>errors.push(e.message));
 page.on('websocket',()=>errors.push('Unexpected world connection'));
 await page.goto('http://127.0.0.1:'+port+'/');
 await page.getByRole('button',{name:'Play',exact:true}).waitFor({timeout:25000});
 assert.equal(await page.locator('html').getAttribute('lang'),'en-US');
 await page.getByLabel('60 FPS').check();
 await page.reload();
 await page.getByRole('button',{name:'Play',exact:true}).click();
 assert.ok(await page.getByLabel('60 FPS').isChecked());
 assert(await page.getByLabel('Email address').isVisible() && await page.getByLabel('Password').isVisible());
 await page.route('**/login.php',r=>r.fulfill({status:200,json:{errorCode:6}}),{times:1});
 await page.getByLabel('Email address').fill('local-test@example.invalid');
 await page.getByLabel('Password').fill('dummy');
 await page.getByRole('button',{name:'Log in'}).click();
 await page.getByLabel('Authentication code').waitFor({timeout:4000});
 assert.equal(await page.locator('#erro').innerText(),'Enter a valid authentication code.');
 await page.getByRole('button',{name:'Back',exact:true}).click();
 await page.unrouteAll();
 const login = page.waitForRequest(r=>new URL(r.url()).pathname==='/login.php' && r.method()==='POST');
 await page.getByRole('button',{name:'Watch',exact:true}).click();
 assert(await page.evaluate(()=>FS.readFile('/init.lua',{encoding:'utf8'}).includes("g_settings.set('locale','en')")));
 await login;
 await page.waitForTimeout(5000);
 assert.deepEqual(errors,[]);
 console.log('English UI, login, simulated 2FA prompt and loaded en locale OK. No world connection.');
 }finally{await browser.close()}
})().catch(e=>{console.error(e);process.exitCode=1});
