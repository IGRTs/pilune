/* The motion of Pilune.
   Each spring only has two numbers: the period (seconds) and the damping. The springs of Windows.UI.Composition take the same two,
   so the Rust version uses this table as it is. */
const SPRING={bam:[.24,.86],truot:[.34,.74],duoi:[.5,.84],mo:[.5,.76],dong:[.34,1]};
const RM=matchMedia('(prefers-reduced-motion:reduce)').matches,later=(f,ms)=>RM?f():setTimeout(f,ms);
for(const[n,[T,z]]of Object.entries(SPRING)){
  const w=2*Math.PI/T,d=w*Math.sqrt(1-z*z),x=t=>z>=1?1-(1+w*t)*Math.exp(-w*t):1-Math.exp(-z*w*t)*(Math.cos(d*t)+z/Math.sqrt(1-z*z)*Math.sin(d*t));
  let D=0;for(let t=0;t<2;t+=.01)if(Math.abs(1-x(t))>.002)D=t+.01;
  const N=Math.round(D/.014),r=document.documentElement.style;
  r.setProperty('--e-'+n,`linear(${Array.from({length:N+1},(_,i)=>i==N?1:+x(i*D/N).toFixed(4)).join()})`);r.setProperty('--d-'+n,D.toFixed(2)+'s');
}

/* The chosen background: the leading edge has a fast spring and the trailing one a slow spring, so it stretches while sliding and then shrinks again. */
const ind=(box,now)=>{const s=box.querySelector('[aria-pressed=true],.on');if(!s||!s.offsetWidth)return;
  let i=box.querySelector(':scope>.ind');if(!i){i=document.createElement('i');i.className='ind';box.prepend(i);now=1}
  const g={left:s.offsetLeft,top:s.offsetTop};g.right=box.clientWidth-g.left-s.offsetWidth;g.bottom=box.clientHeight-g.top-s.offsetHeight;
  const dx=g.left-parseFloat(i.style.left||0),dy=g.top-parseFloat(i.style.top||0);
  if(now)i.style.transition='none';else i.dataset.d=Math.abs(dx)>1?(dx>0?'r':'l'):dy>0?'d':'u';
  for(const e in g)i.style[e]=g[e]+'px';if(now){void i.offsetWidth;i.style.transition=''}};
const arm=(r,now=1)=>r.querySelectorAll('.sgm,.tb,.four,.ops,.wins,.ress').forEach(b=>ind(b,now));
const pick=(b,box)=>{for(const o of box.querySelectorAll('[aria-pressed]'))o.setAttribute('aria-pressed',o==b);ind(box)};

/* Changing text: the old text slides out and the new one in, in the same direction. In numbers only the digits that change slide. */
const roll=(el,h,dir=1)=>{let o=el.querySelector(':scope>.tx');if(!o){el.innerHTML=`<span class="tx">${el.innerHTML}</span>`;el.classList.add('roll');o=el.firstChild}
  if(o.innerHTML==h)return;el.querySelectorAll(':scope>.was').forEach(x=>x.remove());el.style.setProperty('--k',dir);
  o.className='was';const n=document.createElement('span');n.className='tx new';n.innerHTML=h;el.append(n);later(()=>{o.remove();n.classList.remove('new')},340)};
const digits=(el,s)=>{const a=[...s];if(el.childElementCount!=a.length)el.innerHTML=a.map(c=>`<span class="roll"><span class="tx">${c}</span></span>`).join('');else a.forEach((c,i)=>roll(el.children[i],c,1))};
const count=(el,to,dec=0)=>{const a=parseFloat(el.textContent.replace(',','.')),w=v=>el.textContent=v.toFixed(dec).replace('.',',');if(RM)return w(to);
  const t0=performance.now(),D=620,s=()=>{const p=Math.min(1,(performance.now()-t0)/D);w(a+(to-a)*(1-(1-p)**3));if(p<1)requestAnimationFrame(s)};requestAnimationFrame(s)};
const play=(el,c,ms=700)=>{if(!el||RM)return;el.classList.remove(c);void el.offsetWidth;el.classList.add(c);setTimeout(()=>el.classList.remove(c),ms)};

/* Changing the content of a frame: the frame takes the size of the new content. dir: f deeper, b back, x in place. */
const swap=(box,sel,html,dir)=>{const old=[...box.children].filter(e=>e.matches(sel)),o=old.pop(),h0=box.offsetHeight;old.forEach(e=>e.remove());
  const t=document.createElement('template');t.innerHTML=html;const n=t.content.firstElementChild;
  o.classList.remove('in');o.classList.add('out');n.classList.add('in');o.dataset.dir=n.dataset.dir=dir;box.append(n);arm(n);
  box.classList.toggle('shrink',n.offsetHeight<h0);box.style.height=h0+'px';void box.offsetHeight;box.style.height=n.offsetHeight+'px';
  clearTimeout(box._t);box._t=later(()=>{o.remove();n.classList.remove('in');box.style.height=''},720);return n};
