import * as THREE from "three";
import { GLTFLoader } from "three/addons/loaders/GLTFLoader.js";
import { RoomEnvironment } from "three/addons/environments/RoomEnvironment.js";
import type { ToolId } from "@/api/hub/types";

// World-space centers of the gold, silver and bronze platforms in podium.glb.
const positions = [
  new THREE.Vector3(0, 1.64, 0),
  new THREE.Vector3(-4.39, 1.08, 0),
  new THREE.Vector3(4.39, 0.68, 0),
];

function robot(body: THREE.Object3D, variant: number) {
  const part = (name: string) => body.getObjectByName(body.name + "_" + name)!;
  const head = part("head");
  const left = part("left");
  const right = part("right");
  const eyes = head.children
    .filter((obj) => obj.name.startsWith(body.name + "_eye_"))
    .map((eye) => ({ eye, height: eye.scale.y }));
  const phase = variant * 2;
  const accents: { material: THREE.MeshStandardMaterial; original: THREE.Color }[] = [];
  body.traverse((part) => {
    if (!(part instanceof THREE.Mesh) || !(part.material instanceof THREE.MeshStandardMaterial)) return;
    const tone = part.material.color.getHSL({ h: 0, s: 0, l: 0 });
    if (tone.s < 0.44 || tone.l < 0.08) return;
    const material = part.material.clone();
    accents.push({ material, original: material.color.clone() });
    part.material = material;
  });
  const from = new THREE.Vector3();
  let slot = -1;
  let progress = 1;
  return {
    body,
    move(rank: number, animate: boolean, tint?: string) {
      for (const { material, original } of accents) {
        if (tint) material.color.set(tint);
        else material.color.copy(original);
      }
      if (rank === slot) return;
      body.visible = rank >= 0;
      from.copy(body.position);
      progress = animate && slot >= 0 ? 0 : 1;
      slot = rank;
    },
    draw(time: number, delta: number) {
      if (slot < 0) return;
      const target = positions[slot];
      progress = Math.min(1, progress + delta / 0.85);
      const blend = THREE.MathUtils.smoothstep(progress, 0, 1);
      const jump = Math.sin(blend * Math.PI);
      body.position.lerpVectors(from, target, blend);
      body.position.y += jump * (slot === 0 ? 1.15 : 0.85);
      // Crossing robots pass on opposite sides of the podium.
      body.position.z += jump * Math.sign(target.x - from.x) * 1.5;
      body.rotation.y = -body.position.x * 0.07;

      const t = time + phase;
      const sway = Math.sin(t * 1.82);
      const wave = Math.max(0, Math.cos(t * 1.24)) ** 3;
      head.position.y = 1.78 + 0.042 * sway;
      head.rotation.y = 0.21 * Math.sin(t * 1.09);
      head.rotation.z = 0.087 * sway;
      body.rotation.z = 0.035 * sway;
      left.rotation.z = 0.16 * sway;
      right.rotation.z = -0.16 * sway;
      if (variant === 1) {
        left.rotation.z += 0.24 * wave;
        right.rotation.z -= 0.24 * wave;
      } else if (variant === 2) {
        left.rotation.z = 0.38 * wave * Math.sin(9 * t);
      } else {
        right.rotation.z = 0.23 * Math.sin(t * 2.2);
      }
      for (const { eye, height } of eyes) {
        eye.scale.y = height * (t % 3.9 > 3.77 ? 0.09 : 1);
      }
    },
  };
}

export type Podium = Awaited<ReturnType<typeof createPodium>>;

export async function createPodium(canvas: HTMLCanvasElement) {
  const url = new URL("./podium.glb", import.meta.url);
  const { scene: models } = await new GLTFLoader().loadAsync(url.href);
  const scene = new THREE.Scene();
  scene.add(models);
  const robots = models.children
    .filter((body) => body.getObjectByName(body.name + "_head"))
    .map((body, index) => {
      body.visible = false;
      return robot(body, index);
    });
  const slots = positions.map(({ x }, i) => {
    const base = models.getObjectByName("Base" + (i + 1))!;
    const medal = models.getObjectByName("Medal" + (i + 1))!;
    base.position.x = x;
    base.visible = medal.visible = false;
    return { base, medal };
  });

  const camera = new THREE.OrthographicCamera(-7, 7, 3.5, -3.5, 0.1, 80);
  camera.position.set(0, 6.35, 19);
  camera.lookAt(0, 2.78, 0);
  const renderer = new THREE.WebGLRenderer({ canvas, alpha: true, antialias: true });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2));
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.12;
  const room = new RoomEnvironment();
  const generator = new THREE.PMREMGenerator(renderer);
  const environment = generator.fromScene(room);
  scene.environment = environment.texture;
  scene.environmentIntensity = 0.58;
  room.dispose();
  generator.dispose();
  const key = new THREE.DirectionalLight(0xffead8, 2.2);
  key.position.set(-4, 7, 5);
  const rim = new THREE.DirectionalLight(0xe6e3ff, 2.7);
  rim.position.set(4, 4, -4);
  scene.add(key, rim);

  let playing = false;
  let visible = false;
  let elapsed = 0;
  let last = 0;
  function draw(delta: number) {
    elapsed += delta;
    for (const bot of robots) bot.draw(elapsed, playing ? delta : 1);
    renderer.render(scene, camera);
  }
  function frame(now: number) {
    if (now - last < 1000 / 30) return;
    draw(Math.min((now - last) / 1000, 0.08));
    last = now;
  }
  function refresh() {
    renderer.setAnimationLoop(playing && visible ? frame : null);
    draw(0);
  }
  const resize = new ResizeObserver(() => {
    renderer.setSize(canvas.clientWidth, canvas.clientHeight, false);
    draw(0);
  });
  resize.observe(canvas);
  const visibility = new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    refresh();
  });
  visibility.observe(canvas);

  return {
    update(tools: { id: ToolId; color: string }[], animate: boolean) {
      playing = animate;
      // Keep matching models in their original colors. Reuse spare models for other leaders.
      const spare = robots.filter((bot) => !tools.some((t) => t.id === bot.body.name));
      const leaders = tools.map(({ id }) => robots.find((bot) => bot.body.name === id) ?? spare.shift());
      for (const bot of robots) {
        const rank = leaders.indexOf(bot);
        const tool = tools[rank];
        bot.move(rank, playing, tool?.id === bot.body.name ? undefined : tool?.color);
      }
      slots.forEach(({ base, medal }, rank) => {
        const body = leaders[rank]?.body;
        base.visible = medal.visible = !!body;
        if (body && medal.parent !== body) body.add(medal);
      });
      refresh();
    },
    dispose() {
      renderer.setAnimationLoop(null);
      visibility.disconnect();
      resize.disconnect();
      models.traverse((obj) => {
        if (obj instanceof THREE.Mesh) {
          obj.geometry.dispose();
          obj.material.dispose();
        }
      });
      environment.dispose();
      renderer.dispose();
    },
  };
}
