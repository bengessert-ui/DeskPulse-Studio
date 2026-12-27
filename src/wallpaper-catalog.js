const fs = require('fs');
const path = require('path');
const os = require('os');
const http = require('http');
const https = require('https');
const crypto = require('crypto');

const WALLPAPER_CATEGORIES = [
  'Alle',
  'Cyberpunk',
  'Neon',
  'Aurora',
  'Weltraum',
  'Natur',
  'Minimal',
  'Abstract',
  'Lo-Fi',
  'Eigene'
];

const SUPPORTED_VIDEO_EXTENSIONS = ['.mp4', '.webm'];
const SUPPORTED_IMAGE_EXTENSIONS = ['.gif', '.jpg', '.jpeg', '.png', '.webp'];
const SUPPORTED_EXTENSIONS = [...SUPPORTED_VIDEO_EXTENSIONS, ...SUPPORTED_IMAGE_EXTENSIONS];

const BUILT_IN_SHADERS = [
  {
    id: 'shader-aurora-borealis',
    name: 'Aurora Borealis Flow',
    category: 'Aurora',
    type: 'shader',
    shaderId: 'aurora-borealis',
    description: 'Fliessende arktische Nordlichter in Smaragd, Cyan und Violett ueber einem klaren Sternenhimmel.',
    accentHint: '#34d399',
    previewGradient: 'linear-gradient(135deg, #04121f 0%, #0d4a4e 38%, #34d399 68%, #6366f1 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-cyberpunk-grid',
    name: 'Cyberpunk Neon Grid',
    category: 'Cyberpunk',
    type: 'shader',
    shaderId: 'cyberpunk-grid',
    description: 'Endlose Synthwave-Neon-Perspektive mit gluehender Retro-Sonne, Skyline und elektrischem Magenta-Glow.',
    accentHint: '#f43f5e',
    previewGradient: 'linear-gradient(180deg, #0b061d 0%, #2b0f4c 42%, #f43f5e 66%, #120624 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-deep-space-nebula',
    name: 'Deep Space Nebula',
    category: 'Weltraum',
    type: 'shader',
    shaderId: 'deep-space-nebula',
    description: 'Kosmische Gasnebel in Indigo, Violett und Cyan mit Tiefen-Sternenfeld und Sternschnuppen.',
    accentHint: '#8b5cf6',
    previewGradient: 'radial-gradient(circle at 30% 35%, #a855f7 0%, #312e81 42%, #090d1f 85%, #03050c 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-digital-rain',
    name: 'Digital Rain Matrix',
    category: 'Cyberpunk',
    type: 'shader',
    shaderId: 'digital-rain',
    description: 'Kaskadierender digitaler Code-Regen mit leuchtenden Glyphen, Tiefenstaffelung und sanftem CRT-Schimmer.',
    accentHint: '#22c55e',
    previewGradient: 'linear-gradient(180deg, #020b06 0%, #062915 48%, #16a34a 82%, #4ade80 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-liquid-plasma',
    name: 'Liquid Plasma Waves',
    category: 'Abstract',
    type: 'shader',
    shaderId: 'liquid-plasma',
    description: 'Seidige, fliessende Plasma-Wellen und schillernde Lichtkaustiken in Magenta, Blau und Violett.',
    accentHint: '#ec4899',
    previewGradient: 'linear-gradient(135deg, #1a0933 0%, #7c3aed 35%, #ec4899 70%, #38bdf8 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-starfield-warp',
    name: 'Starfield Warp',
    category: 'Weltraum',
    type: 'shader',
    shaderId: 'starfield-warp',
    description: 'Hyperspace-Flug durch tausende leuchtende Sterne mit dynamischen Lichtspuren und sanfter Kamerabewegung.',
    accentHint: '#38bdf8',
    previewGradient: 'radial-gradient(circle at 50% 50%, #38bdf8 0%, #0c4a6e 26%, #050a18 72%, #02040a 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-midnight-rain',
    name: 'Midnight Raindrops',
    category: 'Natur',
    type: 'shader',
    shaderId: 'midnight-rain',
    description: 'Beruhigender Nachtregen auf Glas vor sanft verschwommenen Neon-Stadtlichtern und Bokeh-Reflexen.',
    accentHint: '#60a5fa',
    previewGradient: 'linear-gradient(160deg, #070d1d 0%, #162447 45%, #1e3a5f 75%, #60a5fa 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-bioluminescent-ocean',
    name: 'Bioluminescent Ocean',
    category: 'Natur',
    type: 'shader',
    shaderId: 'bioluminescent-ocean',
    description: 'Tiefsee-Wellen mit leuchtenden tuerkisen Biolumineszenz-Kaemmen und schwebendem Licht-Plankton.',
    accentHint: '#06b6d4',
    previewGradient: 'linear-gradient(180deg, #020c1b 0%, #042f4b 48%, #0891b2 78%, #22d3ee 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-geometric-prism',
    name: 'Geometric Prism Mesh',
    category: 'Minimal',
    type: 'shader',
    shaderId: 'geometric-prism',
    description: 'Animiertes Low-Poly-Kristallnetz mit dynamischen Lichtreflexionen und dezenten Glas-Kanten.',
    accentHint: '#a855f7',
    previewGradient: 'linear-gradient(135deg, #0b1020 0%, #1f163b 40%, #6d28d9 75%, #c084fc 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-lofi-sunset',
    name: 'Lo-Fi Sunset Horizon',
    category: 'Lo-Fi',
    type: 'shader',
    shaderId: 'lofi-sunset',
    description: 'Warmer Lo-Fi-Sonnenuntergang ueber ruhigem Wasser mit schimmernden Wellen, Wolken und Bergsilhouette.',
    accentHint: '#f97316',
    previewGradient: 'linear-gradient(180deg, #1d1135 0%, #6d2849 38%, #f97316 70%, #fbbf24 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-synthwave-drive',
    name: 'Synthwave Outrun Highway',
    category: 'Cyberpunk',
    type: 'shader',
    shaderId: 'synthwave-drive',
    description: 'Endloser Nacht-Highway mit pulsierenden Neon-Leitlinien, Retro-Bergen und beat-reaktiver Horizont-Sonne.',
    accentHint: '#e879f9',
    previewGradient: 'linear-gradient(180deg, #0b0520 0%, #3b0764 45%, #e879f9 72%, #22d3ee 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-fireflies-forest',
    name: 'Mystic Fireflies Forest',
    category: 'Natur',
    type: 'shader',
    shaderId: 'fireflies-forest',
    description: 'Verzauberter Nachtwald mit sanft schwebenden goldenen Gluehwuermchen und Tiefen-Nebel.',
    accentHint: '#a3e635',
    previewGradient: 'linear-gradient(180deg, #040d0a 0%, #0d2b1d 52%, #3f6212 84%, #bef264 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-galaxy-vortex',
    name: 'Spiral Galaxy Vortex',
    category: 'Weltraum',
    type: 'shader',
    shaderId: 'galaxy-vortex',
    description: 'Rotierende Spiralgalaxie mit tausenden leuchtenden Sternenarmen und pulsierendem Quasar-Kern.',
    accentHint: '#818cf8',
    previewGradient: 'radial-gradient(circle at 50% 50%, #e0e7ff 0%, #6366f1 28%, #1e1b4b 64%, #020617 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-neon-hexgrid',
    name: 'Neon Cyber Hexgrid',
    category: 'Neon',
    type: 'shader',
    shaderId: 'neon-hexgrid',
    description: 'Futuristisches OLED-Wabenraster mit wandernden Energie-Impulsen und Musik-Reaktion.',
    accentHint: '#06b6d4',
    previewGradient: 'linear-gradient(135deg, #020617 0%, #083344 48%, #06b6d4 82%, #38bdf8 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-audio-tunnel',
    name: 'Hyper Audio Tunnel',
    category: 'Abstract',
    type: 'shader',
    shaderId: 'audio-tunnel',
    description: 'Hypnotischer 3D-Lichttunnel aus leuchtenden Ringen, der direkt im Takt deiner Musik pulsiert.',
    accentHint: '#f43f5e',
    previewGradient: 'radial-gradient(circle at 50% 50%, #38bdf8 0%, #8b5cf6 36%, #be123c 70%, #090512 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  },
  {
    id: 'shader-sakura-breeze',
    name: 'Sakura Night Breeze',
    category: 'Natur',
    type: 'shader',
    shaderId: 'sakura-breeze',
    description: 'Schwebende Kirschbluetenblaetter vor einer ruhigen japanischen Mondnacht mit warmem Laternen-Schimmer.',
    accentHint: '#f472b6',
    previewGradient: 'linear-gradient(160deg, #0d081d 0%, #3b1345 48%, #be185d 80%, #fbcfe8 100%)',
    resolution: '60fps Live',
    zeroDownload: true
  }
];

const ONLINE_WALLPAPERS = [
  // Cyberpunk (2)
  {
    id: 'online-cyberpunk-tokyo-rain',
    name: 'Neon Tokyo Rain Streets',
    category: 'Cyberpunk',
    type: 'online-video',
    description: 'Regennasse Cyberpunk-Strassen mit leuchtenden Neon-Schildern und Spiegelungen in HD.',
    accentHint: '#f43f5e',
    previewGradient: 'linear-gradient(135deg, #0b0618 0%, #3b0a3d 48%, #f43f5e 80%, #22d3ee 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/3129671/3129671-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2020/05/25/40130-424930032_large.mp4'
    ],
    fallbackShaderId: 'cyberpunk-grid',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },
  {
    id: 'online-cyberpunk-tunnel',
    name: 'Cyber Hyperdrive Tunnel',
    category: 'Cyberpunk',
    type: 'online-video',
    description: 'Futuristischer Neon-Lichttunnel im nahtlosen Endlos-Loop fuer Gaming- & Creator-Setups.',
    accentHint: '#d946ef',
    previewGradient: 'linear-gradient(135deg, #090414 0%, #4c1d95 45%, #d946ef 78%, #38bdf8 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/3129957/3129957-hd_1920_1080_25fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2021/08/04/83866-584742525_large.mp4'
    ],
    fallbackShaderId: 'cyberpunk-grid',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },

  // Neon (2)
  {
    id: 'online-neon-rings',
    name: 'Neon Pulse Rings',
    category: 'Neon',
    type: 'online-video',
    description: 'Leuchtende Neon-Lichtringe und geometrische Reflexe in tiefem Obsidian-Schwarz.',
    accentHint: '#06b6d4',
    previewGradient: 'linear-gradient(135deg, #030712 0%, #0e7490 50%, #22d3ee 80%, #a855f7 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/3141208/3141208-hd_1920_1080_25fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2022/10/18/135425-761676081_large.mp4'
    ],
    fallbackShaderId: 'liquid-plasma',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },
  {
    id: 'online-neon-laser-waves',
    name: 'Electric Laser Waves',
    category: 'Neon',
    type: 'online-video',
    description: 'Dynamische Neon-Laserwellen in Cyan und Violett mit fliessender Tiefenbewegung.',
    accentHint: '#a855f7',
    previewGradient: 'linear-gradient(135deg, #070518 0%, #5b21b6 45%, #a855f7 76%, #38bdf8 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/4990231/4990231-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2021/04/12/70796-538877060_large.mp4'
    ],
    fallbackShaderId: 'liquid-plasma',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },

  // Aurora (2)
  {
    id: 'online-aurora-iceland',
    name: 'Iceland Northern Lights',
    category: 'Aurora',
    type: 'online-video',
    description: 'Echte Zeitraffer-Aufnahme gruener und tuerkiser Polarlichter ueber islandischer Nachtlandschaft.',
    accentHint: '#10b981',
    previewGradient: 'linear-gradient(180deg, #020d14 0%, #064e3b 48%, #10b981 78%, #34d399 100%)',
    thumbnailUrl: 'https://images.pexels.com/videos/852435/free-video-852435.jpg?auto=compress&cs=tinysrgb&w=640',
    videoUrl: 'https://videos.pexels.com/video-files/852435/852435-hd_1920_1080_30fps.mp4',
    fallbackUrls: [],
    fallbackShaderId: 'aurora-borealis',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },
  {
    id: 'mb-8980',
    name: 'Lucy’s Apartment (Cyberpunk)',
    category: 'Cyberpunk',
    type: 'online-video',
    source: 'MotionBGs',
    description: 'Animiertes Cyberpunk-Edgerunners-Fenster mit Neon-Skyline und sanftem Lichtspiel.',
    accentHint: '#f43f5e',
    previewGradient: 'linear-gradient(135deg, #0d0521 0%, #701a75 50%, #f43f5e 100%)',
    thumbnailUrl: 'https://motionbgs.com/i/c/546x308/media/8980/lucys-apartment.3840x2160.jpg',
    previewVideoUrl: 'https://motionbgs.com/media/8980/lucys-apartment.960x540.mp4',
    videoUrl: 'https://motionbgs.com/media/8980/lucys-apartment.1920x1080.mp4',
    fallbackUrls: ['https://motionbgs.com/dl/hd/8980', 'https://motionbgs.com/media/8980/lucys-apartment.960x540.mp4'],
    fallbackShaderId: 'cyberpunk-grid',
    resolution: '1080p HD',
    license: 'MotionBGs'
  },

  // Weltraum (2)
  {
    id: 'mb-10477',
    name: 'Ghost of Night City',
    category: 'Cyberpunk',
    type: 'online-video',
    source: 'MotionBGs',
    description: 'Atmosphaerische 4K-Cyberpunk-Szene mit Regen, Neon-Spiegelungen und animierter Beleuchtung.',
    accentHint: '#38bdf8',
    previewGradient: 'linear-gradient(135deg, #020617 0%, #1e1b4b 50%, #38bdf8 100%)',
    thumbnailUrl: 'https://motionbgs.com/i/c/546x308/media/10477/talia-yang-ghost-of-night-city.3840x2160.jpg',
    previewVideoUrl: 'https://motionbgs.com/media/10477/talia-yang-ghost-of-night-city.960x540.mp4',
    videoUrl: 'https://motionbgs.com/media/10477/talia-yang-ghost-of-night-city.1920x1080.mp4',
    fallbackUrls: ['https://motionbgs.com/dl/hd/10477', 'https://motionbgs.com/media/10477/talia-yang-ghost-of-night-city.960x540.mp4'],
    fallbackShaderId: 'cyberpunk-grid',
    resolution: '1080p HD',
    license: 'MotionBGs'
  },
  {
    id: 'online-space-earth-orbit',
    name: 'Earth From Orbit',
    category: 'Weltraum',
    type: 'online-video',
    description: 'Majestaetischer Blick aus dem Orbit auf die blaue Atmosphaere und leuchtende Stadtlichter der Erde.',
    accentHint: '#38bdf8',
    previewGradient: 'linear-gradient(150deg, #010409 0%, #0c4a6e 52%, #0284c7 80%, #7dd3fc 100%)',
    thumbnailUrl: 'https://images.pexels.com/videos/854261/free-video-854261.jpg?auto=compress&cs=tinysrgb&w=640',
    videoUrl: 'https://videos.pexels.com/video-files/854261/854261-hd_1920_1080_30fps.mp4',
    fallbackUrls: [],
    fallbackShaderId: 'starfield-warp',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },

  // Natur (2)
  {
    id: 'online-nature-ocean-waves',
    name: 'Midnight Ocean Swell',
    category: 'Natur',
    type: 'online-video',
    description: 'Beruhigende dunkle Ozeanwellen in sanfter Zeitlupe fuer entspanntes Arbeiten.',
    accentHint: '#0ea5e9',
    previewGradient: 'linear-gradient(180deg, #031326 0%, #075985 52%, #0ea5e9 84%, #bae6fd 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/1093662/1093662-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2020/04/18/36463-409986431_large.mp4'
    ],
    fallbackShaderId: 'bioluminescent-ocean',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },
  {
    id: 'online-nature-misty-forest',
    name: 'Misty Nordic Pines',
    category: 'Natur',
    type: 'online-video',
    description: 'Sanft ziehender Morgennebel ueber einem tiefgruenen nordischen Kiefernwald.',
    accentHint: '#22c55e',
    previewGradient: 'linear-gradient(180deg, #091512 0%, #14362a 48%, #15803d 82%, #86efac 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/3571264/3571264-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2020/07/30/45961-447087782_large.mp4'
    ],
    fallbackShaderId: 'midnight-rain',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },

  // Minimal (2)
  {
    id: 'online-minimal-dark-silk',
    name: 'Obsidian Dark Silk',
    category: 'Minimal',
    type: 'online-video',
    description: 'Ultra-minimale dunkle Seidenwellen fuer maximalen Kontrast unter Kacheln und Widgets.',
    accentHint: '#94a3b8',
    previewGradient: 'linear-gradient(135deg, #05070c 0%, #1e293b 52%, #475569 84%, #cbd5e1 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/3129576/3129576-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2021/09/11/88207-602915574_large.mp4'
    ],
    fallbackShaderId: 'geometric-prism',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },
  {
    id: 'online-minimal-glass-waves',
    name: 'Frosted Glass Ripples',
    category: 'Minimal',
    type: 'online-video',
    description: 'Ruhige, lichtbrechende Glaswellen in modernem Schieferblau und Eisweiss.',
    accentHint: '#38bdf8',
    previewGradient: 'linear-gradient(135deg, #0a1220 0%, #1e3a5f 50%, #38bdf8 86%, #e0f2fe 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/3130182/3130182-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2022/04/05/112949-696356995_large.mp4'
    ],
    fallbackShaderId: 'geometric-prism',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },

  // Abstract (2)
  {
    id: 'online-abstract-liquid-ink',
    name: 'Fluid Ink Bloom',
    category: 'Abstract',
    type: 'online-video',
    description: 'Schwerelos fliessende Farbwolken in Indigo, Gold und Magenta in 1080p Zeitlupe.',
    accentHint: '#ec4899',
    previewGradient: 'linear-gradient(135deg, #12061f 0%, #701a75 45%, #ec4899 78%, #fb923c 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/2611250/2611250-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2020/03/28/34461-402003152_large.mp4'
    ],
    fallbackShaderId: 'liquid-plasma',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },
  {
    id: 'online-abstract-gold-particles',
    name: 'Golden Dust Bokeh',
    category: 'Abstract',
    type: 'online-video',
    description: 'Schwebende goldene Lichtpartikel und sanftes Bokeh auf tiefdunklem Studio-Hintergrund.',
    accentHint: '#f59e0b',
    previewGradient: 'linear-gradient(135deg, #0c0905 0%, #451a03 48%, #d97706 80%, #fde68a 100%)',
    videoUrl: 'https://videos.pexels.com/video-files/3129977/3129977-hd_1920_1080_30fps.mp4',
    fallbackUrls: [
      'https://cdn.pixabay.com/video/2020/06/22/42802-432087091_large.mp4'
    ],
    fallbackShaderId: 'liquid-plasma',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  },

  // Lo-Fi (2)
  {
    id: 'mb-4200',
    name: 'Cyberpunk Cityscape Rain',
    category: 'Lo-Fi',
    type: 'online-video',
    source: 'MotionBGs',
    description: 'Dunkle futuristische Skyline mit sanftem Regen und leuchtenden Stadtlichtern.',
    accentHint: '#38bdf8',
    previewGradient: 'linear-gradient(160deg, #120d1d 0%, #1e293b 48%, #38bdf8 100%)',
    thumbnailUrl: 'https://motionbgs.com/i/c/546x308/media/4200/cyberpunk-cityscape.jpg',
    previewVideoUrl: 'https://motionbgs.com/media/4200/cyberpunk-cityscape.960x540.mp4',
    videoUrl: 'https://motionbgs.com/media/4200/cyberpunk-cityscape.1920x1080.mp4',
    fallbackUrls: ['https://motionbgs.com/dl/hd/4200', 'https://motionbgs.com/media/4200/cyberpunk-cityscape.960x540.mp4'],
    fallbackShaderId: 'midnight-rain',
    resolution: '1080p HD',
    license: 'MotionBGs'
  },
  {
    id: 'online-lofi-sunset-clouds',
    name: 'Lo-Fi Pastel Clouds',
    category: 'Lo-Fi',
    type: 'online-video',
    description: 'Sanft gleitende Abendwolken in Pastell-Orange, Rosa und Daemmerungs-Violett.',
    accentHint: '#f97316',
    previewGradient: 'linear-gradient(180deg, #1e1338 0%, #7c2d68 44%, #f97316 78%, #fde047 100%)',
    thumbnailUrl: 'https://images.pexels.com/videos/855029/free-video-855029.jpg?auto=compress&cs=tinysrgb&w=640',
    videoUrl: 'https://videos.pexels.com/video-files/855029/855029-hd_1920_1080_30fps.mp4',
    fallbackUrls: [],
    fallbackShaderId: 'lofi-sunset',
    resolution: '1080p HD',
    license: 'Pexels / CC0'
  }
];

// Auto-enrich Pexels curated entries with verified real thumbnailUrl
for (const wp of ONLINE_WALLPAPERS) {
  if (!wp.thumbnailUrl && wp.videoUrl && wp.videoUrl.includes('videos.pexels.com/video-files/')) {
    const m = wp.videoUrl.match(/video-files\/(\d+)\//);
    if (m && m[1] !== '4990231') {
      wp.thumbnailUrl = `https://images.pexels.com/videos/${m[1]}/free-video-${m[1]}.jpg?auto=compress&cs=tinysrgb&w=640`;
    }
  }
  if (!wp.source) wp.source = 'Pexels HD';
}

function getDefaultUserDataDir() {
  if (process.env.APPDATA) {
    return path.join(process.env.APPDATA, 'DeskPulse Studio');
  }
  return path.join(os.homedir(), 'AppData', 'Roaming', 'DeskPulse Studio');
}

function resolveUserDataDir(userDataDir) {
  if (typeof userDataDir === 'string' && userDataDir.trim()) {
    return userDataDir.trim();
  }
  return getDefaultUserDataDir();
}

function getWallpapersDir(userDataDir) {
  return path.join(resolveUserDataDir(userDataDir), 'wallpapers');
}

function getCustomWallpapersDir(userDataDir) {
  return path.join(getWallpapersDir(userDataDir), 'custom');
}

function getCacheWallpapersDir(userDataDir) {
  return path.join(getWallpapersDir(userDataDir), 'cache');
}

function getCustomManifestPath(userDataDir) {
  return path.join(getCustomWallpapersDir(userDataDir), 'manifest.json');
}

function ensureDir(dirPath) {
  fs.mkdirSync(dirPath, { recursive: true });
  return dirPath;
}

function sanitizeId(raw) {
  return String(raw || 'wallpaper')
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 80) || 'wallpaper';
}

function writeJsonAtomic(filePath, data) {
  ensureDir(path.dirname(filePath));
  const payload = JSON.stringify(data, null, 2);
  const tmpPath = `${filePath}.tmp-${process.pid}-${Date.now()}`;
  fs.writeFileSync(tmpPath, payload, 'utf-8');
  try {
    fs.renameSync(tmpPath, filePath);
  } catch {
    fs.writeFileSync(filePath, payload, 'utf-8');
    try {
      if (fs.existsSync(tmpPath)) fs.unlinkSync(tmpPath);
    } catch {}
  }
}

function readCustomManifest(userDataDir) {
  const manifestPath = getCustomManifestPath(userDataDir);
  if (!fs.existsSync(manifestPath)) return [];
  try {
    const raw = fs.readFileSync(manifestPath, 'utf-8').replace(/^\uFEFF/, '');
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

function classifyExtension(ext) {
  const lower = String(ext || '').toLowerCase();
  if (SUPPORTED_VIDEO_EXTENSIONS.includes(lower)) return 'custom-video';
  if (SUPPORTED_IMAGE_EXTENSIONS.includes(lower)) return 'custom-image';
  return null;
}

function getCachedFilePath(userDataDir, itemId) {
  const safeId = sanitizeId(itemId);
  const cacheDir = getCacheWallpapersDir(userDataDir);
  const candidateCache = path.join(cacheDir, `${safeId}.mp4`);
  if (fs.existsSync(candidateCache)) {
    try {
      if (fs.statSync(candidateCache).size > 8192) return candidateCache;
    } catch {}
  }
  const legacyDirect = path.join(getWallpapersDir(userDataDir), `${safeId}.mp4`);
  if (fs.existsSync(legacyDirect)) {
    try {
      if (fs.statSync(legacyDirect).size > 8192) return legacyDirect;
    } catch {}
  }
  return null;
}

function listCustomWallpapers(userDataDir) {
  const resolvedDir = resolveUserDataDir(userDataDir);
  const customDir = getCustomWallpapersDir(resolvedDir);
  if (!fs.existsSync(customDir)) return [];

  const manifestEntries = readCustomManifest(resolvedDir);
  const byFileLower = new Map();
  const validEntries = [];
  let manifestDirty = false;

  for (const entry of manifestEntries) {
    if (!entry || !entry.filePath) {
      manifestDirty = true;
      continue;
    }
    const targetPath = path.isAbsolute(entry.filePath)
      ? entry.filePath
      : path.join(customDir, entry.filePath);

    if (!fs.existsSync(targetPath)) {
      manifestDirty = true;
      continue;
    }
    const ext = path.extname(targetPath).toLowerCase();
    const detectedType = classifyExtension(ext);
    if (!detectedType) {
      manifestDirty = true;
      continue;
    }
    const normalized = {
      id: entry.id || `custom-${sanitizeId(path.basename(targetPath, ext))}`,
      name: entry.name || path.basename(targetPath, ext),
      type: entry.type === 'custom-video' || entry.type === 'custom-image' ? entry.type : detectedType,
      filePath: targetPath,
      category: 'Eigene',
      description: entry.description || (detectedType === 'custom-video' ? 'Eigenes Live-Video-Wallpaper' : 'Eigenes Bild-Wallpaper'),
      accentHint: entry.accentHint || '#38bdf8',
      previewGradient:
        entry.previewGradient ||
        (detectedType === 'custom-video'
          ? 'linear-gradient(135deg, #0f172a 0%, #1d4ed8 55%, #38bdf8 100%)'
          : 'linear-gradient(135deg, #0f172a 0%, #334155 55%, #94a3b8 100%)'),
      extension: ext,
      sizeBytes: typeof entry.sizeBytes === 'number' ? entry.sizeBytes : (() => {
        try { return fs.statSync(targetPath).size; } catch { return 0; }
      })(),
      addedAt: entry.addedAt || new Date().toISOString()
    };
    validEntries.push(normalized);
    byFileLower.set(path.resolve(targetPath).toLowerCase(), normalized);
  }

  // Auto-discover any media files dropped directly into wallpapers/custom/
  try {
    const dirFiles = fs.readdirSync(customDir);
    for (const fileName of dirFiles) {
      if (fileName === 'manifest.json' || fileName.endsWith('.tmp') || fileName.includes('.tmp-')) continue;
      const fullPath = path.join(customDir, fileName);
      let stat;
      try {
        stat = fs.statSync(fullPath);
      } catch {
        continue;
      }
      if (!stat.isFile()) continue;
      const ext = path.extname(fileName).toLowerCase();
      const detectedType = classifyExtension(ext);
      if (!detectedType) continue;
      const resolvedKey = path.resolve(fullPath).toLowerCase();
      if (byFileLower.has(resolvedKey)) continue;

      const base = path.basename(fileName, ext);
      const discovered = {
        id: `custom-${sanitizeId(base)}-${crypto.createHash('sha1').update(resolvedKey).digest('hex').slice(0, 6)}`,
        name: base,
        type: detectedType,
        filePath: fullPath,
        category: 'Eigene',
        description: detectedType === 'custom-video' ? 'Eigenes Live-Video-Wallpaper' : 'Eigenes Bild-Wallpaper',
        accentHint: '#38bdf8',
        previewGradient:
          detectedType === 'custom-video'
            ? 'linear-gradient(135deg, #0f172a 0%, #1d4ed8 55%, #38bdf8 100%)'
            : 'linear-gradient(135deg, #0f172a 0%, #334155 55%, #94a3b8 100%)',
        extension: ext,
        sizeBytes: stat.size,
        addedAt: stat.mtime ? stat.mtime.toISOString() : new Date().toISOString()
      };
      validEntries.push(discovered);
      byFileLower.set(resolvedKey, discovered);
      manifestDirty = true;
    }
  } catch {}

  if (manifestDirty) {
    try {
      writeJsonAtomic(getCustomManifestPath(resolvedDir), validEntries);
    } catch {}
  }

  validEntries.sort((a, b) => String(b.addedAt || '').localeCompare(String(a.addedAt || '')));
  return validEntries;
}

/**
 * Copies a local video/image wallpaper into %APPDATA%\DeskPulse Studio\wallpapers\custom\
 * and persists metadata in manifest.json.
 *
 * Primary signature: importCustomWallpaper(sourcePath, customName, userDataDir?)
 * Also tolerates:    importCustomWallpaper(userDataDir, sourcePath, customName)
 */
function importCustomWallpaper(arg1, arg2, arg3) {
  let sourcePath = arg1;
  let customName = arg2;
  let userDataDir = arg3;

  // Support optional options-object invocation
  if (arg1 && typeof arg1 === 'object') {
    sourcePath = arg1.sourcePath;
    customName = arg1.customName || arg1.name;
    userDataDir = arg1.userDataDir;
  } else if (
    typeof arg1 === 'string' &&
    typeof arg2 === 'string' &&
    fs.existsSync(arg1) &&
    fs.existsSync(arg2)
  ) {
    try {
      const s1 = fs.statSync(arg1);
      const s2 = fs.statSync(arg2);
      if (s1.isDirectory() && s2.isFile() && classifyExtension(path.extname(arg2))) {
        userDataDir = arg1;
        sourcePath = arg2;
        customName = typeof arg3 === 'string' ? arg3 : '';
      }
    } catch {}
  }

  if (typeof sourcePath !== 'string' || !sourcePath.trim()) {
    throw new Error('Kein gueltiger Quelldateipfad angegeben.');
  }

  const normalizedSource = path.resolve(sourcePath.trim());
  if (!fs.existsSync(normalizedSource)) {
    throw new Error(`Datei nicht gefunden: ${normalizedSource}`);
  }

  const stat = fs.statSync(normalizedSource);
  if (!stat.isFile()) {
    throw new Error(`Der Pfad ist keine Datei: ${normalizedSource}`);
  }

  const ext = path.extname(normalizedSource).toLowerCase();
  const mediaType = classifyExtension(ext);
  if (!mediaType) {
    throw new Error(
      `Nicht unterstuetztes Dateiformat "${ext || '(ohne Endung)'}". Erlaubt: ${SUPPORTED_EXTENSIONS.join(', ')}`
    );
  }

  const resolvedUserData = resolveUserDataDir(userDataDir);
  const customDir = ensureDir(getCustomWallpapersDir(resolvedUserData));

  const fallbackName = path.basename(normalizedSource, ext);
  const displayName =
    typeof customName === 'string' && customName.trim()
      ? customName.trim().slice(0, 80)
      : fallbackName;

  const uniqueToken = `${Date.now().toString(36)}-${crypto.randomBytes(3).toString('hex')}`;
  const id = `custom-${uniqueToken}`;
  const slug = sanitizeId(displayName).slice(0, 36);
  const destFileName = `${id}-${slug}${ext}`;
  const destPath = path.join(customDir, destFileName);

  const existing = listCustomWallpapers(resolvedUserData);
  fs.copyFileSync(normalizedSource, destPath);

  const metadata = {
    id,
    name: displayName,
    type: mediaType,
    filePath: destPath,
    category: 'Eigene',
    description: mediaType === 'custom-video' ? 'Eigenes Live-Video-Wallpaper' : 'Eigenes Bild-Wallpaper',
    accentHint: '#38bdf8',
    previewGradient:
      mediaType === 'custom-video'
        ? 'linear-gradient(135deg, #0f172a 0%, #1d4ed8 55%, #38bdf8 100%)'
        : 'linear-gradient(135deg, #0f172a 0%, #334155 55%, #94a3b8 100%)',
    extension: ext,
    sizeBytes: stat.size,
    addedAt: new Date().toISOString()
  };

  const destResolvedLower = path.resolve(destPath).toLowerCase();
  const updated = [
    metadata,
    ...existing.filter(
      (item) =>
        item.id !== metadata.id &&
        path.resolve(item.filePath || '').toLowerCase() !== destResolvedLower
    )
  ];
  writeJsonAtomic(getCustomManifestPath(resolvedUserData), updated);

  return metadata;
}

function deleteCustomWallpaper(userDataDir, id) {
  if (!id) {
    return { ok: false, error: 'Keine Wallpaper-ID angegeben.' };
  }
  const resolvedUserData = resolveUserDataDir(userDataDir);
  const items = listCustomWallpapers(resolvedUserData);
  const target = items.find((item) => item.id === id);
  if (!target) {
    return { ok: false, error: `Wallpaper nicht gefunden: ${id}` };
  }

  try {
    if (target.filePath && fs.existsSync(target.filePath)) {
      fs.unlinkSync(target.filePath);
    }
  } catch (err) {
    return { ok: false, error: `Datei konnte nicht geloescht werden: ${err.message}` };
  }

  const remaining = items.filter((item) => item.id !== id);
  writeJsonAtomic(getCustomManifestPath(resolvedUserData), remaining);
  return { ok: true, deletedId: id, remainingCount: remaining.length };
}

function downloadSingleUrl(targetUrl, destPath, options = {}) {
  const {
    maxRedirects = 6,
    timeoutMs = 25000,
    onProgress = null,
    itemId = ''
  } = options;

  return new Promise((resolve, reject) => {
    let settled = false;
    const finishErr = (err) => {
      if (settled) return;
      settled = true;
      reject(err);
    };
    const finishOk = (result) => {
      if (settled) return;
      settled = true;
      resolve(result);
    };

    const requestUrl = (currentUrl, redirectCount) => {
      if (redirectCount > maxRedirects) {
        finishErr(new Error('Zu viele HTTP-Weiterleitungen.'));
        return;
      }

      let parsedUrl;
      try {
        parsedUrl = new URL(currentUrl);
      } catch {
        finishErr(new Error(`Ungueltige URL: ${currentUrl}`));
        return;
      }

      const client = parsedUrl.protocol === 'http:' ? http : https;
      const reqHeaders = {
        'User-Agent': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/125.0 Safari/537.36',
        Accept: 'video/mp4,video/webm,image/*,*/*;q=0.8'
      };
      if (parsedUrl.hostname.includes('motionbgs.com')) {
        reqHeaders.Referer = 'https://motionbgs.com/';
      }
      const req = client.get(
        parsedUrl,
        {
          headers: reqHeaders,
          timeout: timeoutMs
        },
        (res) => {
          const status = res.statusCode || 0;

          if (status >= 300 && status < 400 && res.headers.location) {
            res.resume();
            let nextUrl;
            try {
              nextUrl = new URL(res.headers.location, parsedUrl).toString();
            } catch {
              finishErr(new Error(`Ungueltiges Redirect-Ziel: ${res.headers.location}`));
              return;
            }
            requestUrl(nextUrl, redirectCount + 1);
            return;
          }

          if (status < 200 || status >= 300) {
            res.resume();
            finishErr(new Error(`HTTP-Fehler ${status}`));
            return;
          }

          const contentType = String(res.headers['content-type'] || '').toLowerCase();
          if (contentType.includes('text/html') || contentType.includes('application/json')) {
            res.resume();
            finishErr(new Error(`Unerwarteter Content-Type: ${contentType}`));
            return;
          }

          const totalBytes = parseInt(res.headers['content-length'] || '0', 10) || 0;
          const partPath = `${destPath}.part-${process.pid}-${Date.now()}`;
          ensureDir(path.dirname(destPath));

          const fileStream = fs.createWriteStream(partPath);
          let downloadedBytes = 0;
          let lastEmit = 0;

          const cleanupPart = () => {
            try {
              fileStream.destroy();
            } catch {}
            try {
              if (fs.existsSync(partPath)) fs.unlinkSync(partPath);
            } catch {}
          };

          res.on('data', (chunk) => {
            downloadedBytes += chunk.length;
            if (typeof onProgress === 'function') {
              const now = Date.now();
              if (now - lastEmit >= 120 || (totalBytes > 0 && downloadedBytes >= totalBytes)) {
                lastEmit = now;
                try {
                  onProgress({
                    id: itemId,
                    downloadedBytes,
                    totalBytes,
                    percent: totalBytes > 0 ? Math.min(100, Math.round((downloadedBytes / totalBytes) * 100)) : null
                  });
                } catch {}
              }
            }
          });

          res.on('error', (err) => {
            cleanupPart();
            finishErr(err);
          });

          fileStream.on('error', (err) => {
            res.destroy();
            cleanupPart();
            finishErr(err);
          });

          fileStream.on('finish', () => {
            fileStream.close(() => {
              if (downloadedBytes < 8192) {
                cleanupPart();
                finishErr(new Error('Heruntergeladene Videodatei ist zu klein oder beschaedigt.'));
                return;
              }
              try {
                if (fs.existsSync(destPath)) {
                  try { fs.unlinkSync(destPath); } catch {}
                }
                fs.renameSync(partPath, destPath);
              } catch {
                try {
                  fs.copyFileSync(partPath, destPath);
                  fs.unlinkSync(partPath);
                } catch (copyErr) {
                  cleanupPart();
                  finishErr(copyErr);
                  return;
                }
              }

              if (typeof onProgress === 'function') {
                try {
                  onProgress({
                    id: itemId,
                    downloadedBytes,
                    totalBytes: totalBytes || downloadedBytes,
                    percent: 100
                  });
                } catch {}
              }

              finishOk({
                filePath: destPath,
                sizeBytes: downloadedBytes,
                contentType
              });
            });
          });

          res.pipe(fileStream);
        }
      );

      req.on('timeout', () => {
        req.destroy(new Error(`Zeitueberschreitung nach ${Math.round(timeoutMs / 1000)}s.`));
      });

      req.on('error', (err) => {
        finishErr(err);
      });
    };

    requestUrl(targetUrl, 0);
  });
}

function getDownloadedManifestPath(userDataDir) {
  return path.join(getCacheWallpapersDir(resolveUserDataDir(userDataDir)), 'downloaded-manifest.json');
}

function readDownloadedManifest(userDataDir) {
  const p = getDownloadedManifestPath(userDataDir);
  if (!fs.existsSync(p)) return [];
  try {
    const arr = JSON.parse(fs.readFileSync(p, 'utf8'));
    return Array.isArray(arr) ? arr.filter((x) => x && x.id && x.filePath && fs.existsSync(x.filePath)) : [];
  } catch {
    return [];
  }
}

function saveDownloadedItem(userDataDir, item, filePath) {
  const list = readDownloadedManifest(userDataDir).filter((x) => x.id !== item.id);
  list.unshift({
    ...item,
    cached: true,
    filePath,
    savedAt: Date.now()
  });
  try {
    writeJsonAtomic(getDownloadedManifestPath(userDataDir), list.slice(0, 80));
  } catch {}
}

function fetchTextFollow(targetUrl, maxRedirects = 5, timeoutMs = 8000) {
  return new Promise((resolve, reject) => {
    const go = (url, hops) => {
      if (hops > maxRedirects) return reject(new Error('Zu viele Weiterleitungen'));
      let parsed;
      try { parsed = new URL(url); } catch (e) { return reject(e); }
      const client = parsed.protocol === 'http:' ? http : https;
      const req = client.get(parsed, {
        headers: {
          'User-Agent': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/125.0 Safari/537.36',
          Accept: 'text/html,application/json,*/*;q=0.8'
        },
        timeout: timeoutMs
      }, (res) => {
        if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
          res.resume();
          return go(new URL(res.headers.location, parsed).href, hops + 1);
        }
        if (res.statusCode < 200 || res.statusCode >= 300) {
          res.resume();
          return reject(new Error(`HTTP ${res.statusCode}`));
        }
        let body = '';
        res.setEncoding('utf8');
        res.on('data', (c) => { body += c; });
        res.on('end', () => resolve({ url: parsed.href, body }));
      });
      req.on('timeout', () => req.destroy(new Error('Timeout')));
      req.on('error', reject);
    };
    go(targetUrl, 0);
  });
}

const MB_CATEGORY_ACCENTS = {
  popular: '#38bdf8',
  cyberpunk: '#f43f5e',
  anime: '#a855f7',
  gaming: '#22c55e',
  cars: '#f97316',
  space: '#6366f1',
  nature: '#10b981',
  lofi: '#fb923c',
  'sci-fi': '#38bdf8',
  fantasy: '#c084fc',
  abstract: '#ec4899',
  dark: '#94a3b8',
  neon: '#22d3ee',
  city: '#60a5fa',
  minimal: '#cbd5e1',
  retro: '#e879f9'
};

function parseMotionBgsHtml(html, categoryLabel = 'Live') {
  const items = [];
  const seen = new Set();
  // Match anchor cards linking to /<slug> containing /media/<id>/<file>.jpg
  const cardRe = /<a[^>]*title="([^"]+)"[^>]*href=\/?([a-z0-9-]+)[^>]*>([\s\S]{0,1400}?)<\/a>/gi;
  let m;
  while ((m = cardRe.exec(html)) !== null) {
    const rawTitle = m[1].replace(/\s*live\s+wallpaper\s*$/i, '').trim();
    const slug = m[2].trim();
    const inner = m[3];
    const mediaMatch = inner.match(/\/media\/(\d+)\/([^"'\s<>]+\.(?:jpg|jpeg|png))(?:\.webp)?/i);
    if (!mediaMatch) continue;
    const mediaId = mediaMatch[1];
    const imgFile = mediaMatch[2];
    const id = `mb-${mediaId}`;
    if (seen.has(id)) continue;
    seen.add(id);

    const baseSlug = imgFile.replace(/\.(?:3840x2160|1920x1080|2560x1440)?\.(?:jpg|jpeg|png)$/i, '');
    const is4k = /3840x2160/i.test(imgFile) || /4K/i.test(inner);
    const catKey = String(categoryLabel || 'cyberpunk').toLowerCase();
    items.push({
      id,
      name: rawTitle || slug.replace(/-/g, ' '),
      category: categoryLabel,
      type: 'online-video',
      source: 'MotionBGs',
      resolution: is4k ? '4K / 1080p HD' : '1080p HD',
      description: 'Animiertes Live-Wallpaper (Hover fuer Vorschau, Klick fuer HD-Download)',
      accentHint: MB_CATEGORY_ACCENTS[catKey] || '#38bdf8',
      thumbnailUrl: `https://motionbgs.com/i/c/546x308/media/${mediaId}/${imgFile}`,
      previewVideoUrl: `https://motionbgs.com/media/${mediaId}/${baseSlug}.960x540.mp4`,
      videoUrl: `https://motionbgs.com/media/${mediaId}/${baseSlug}.1920x1080.mp4`,
      fallbackUrls: [
        `https://motionbgs.com/dl/hd/${mediaId}`,
        `https://motionbgs.com/media/${mediaId}/${baseSlug}.960x540.mp4`
      ],
      fallbackShaderId: catKey === 'space' ? 'deep-space-nebula' : (catKey === 'nature' ? 'bioluminescent-ocean' : 'cyberpunk-grid')
    });
    if (items.length >= 24) break;
  }
  return items;
}

async function browseOnlineWallpapers({ source = 'motionbgs', category = 'cyberpunk', query = '', page = 1 } = {}) {
  const safeQuery = String(query || '').trim();
  const safeCat = String(category || 'cyberpunk').trim().toLowerCase();
  const safePage = Math.max(1, Number(page) || 1);

  if (source === 'wallhaven') {
    const q = encodeURIComponent(safeQuery || safeCat || 'cyberpunk');
    const url = `https://wallhaven.cc/api/v1/search?q=${q}&categories=111&purity=100&atleast=1920x1080&sorting=toplist&page=${safePage}`;
    try {
      const { body } = await fetchTextFollow(url, 4, 8000);
      const parsed = JSON.parse(body);
      const list = Array.isArray(parsed.data) ? parsed.data : [];
      const items = list.slice(0, 24).map((d) => ({
        id: `wh-${d.id}`,
        name: `Wallhaven ${d.resolution || '4K'} #${d.id}`,
        category: safeQuery || safeCat || '4K Online',
        type: 'online-image',
        source: 'Wallhaven 4K',
        resolution: d.resolution || '4K UHD',
        description: `Ultra-HD Hintergrund (${d.resolution || 'HD'}) · ${d.views || 0} Aufrufe`,
        accentHint: (Array.isArray(d.colors) && d.colors[0]) || '#38bdf8',
        thumbnailUrl: (d.thumbs && (d.thumbs.large || d.thumbs.original || d.thumbs.small)) || d.path,
        imageUrl: d.path,
        videoUrl: d.path,
        fallbackShaderId: 'aurora-borealis'
      }));
      return { ok: true, source: 'wallhaven', items, page: safePage };
    } catch (err) {
      return { ok: false, source: 'wallhaven', items: [], error: err.message };
    }
  }

  // Default: MotionBGs (Real animated MP4 live wallpapers with verified /<page>/ pagination!)
  const pageSuffix = safePage > 1 ? `${safePage}/` : '';
  const slugTag = encodeURIComponent((safeQuery || safeCat || 'popular').toLowerCase().replace(/\s+/g, '-'));
  let urlsToTry;
  if (safeQuery) {
    urlsToTry = [
      `https://motionbgs.com/tag:${slugTag}/${pageSuffix}`,
      `https://motionbgs.com/search?q=${encodeURIComponent(safeQuery)}${safePage > 1 ? `&page=${safePage}` : ''}`
    ];
  } else if (safeCat === 'popular' || safeCat === 'trending') {
    urlsToTry = [`https://motionbgs.com/popular/${pageSuffix}`, `https://motionbgs.com/${pageSuffix}`];
  } else {
    urlsToTry = [`https://motionbgs.com/tag:${slugTag}/${pageSuffix}`];
  }

  for (const url of urlsToTry) {
    try {
      const { body } = await fetchTextFollow(url, 5, 9000);
      const items = parseMotionBgsHtml(body, safeQuery || safeCat);
      if (items.length > 0) {
        return { ok: true, source: 'motionbgs', items, page: safePage, hasMore: items.length >= 12 };
      }
    } catch {}
  }

  // Fallback to curated MotionBGs + Pexels videos on page 1 if site search had no tag match
  return {
    ok: true,
    source: 'motionbgs',
    items: safePage === 1 ? ONLINE_WALLPAPERS.filter((w) => w.thumbnailUrl) : [],
    page: safePage,
    hasMore: false
  };
}

async function downloadOnlineWallpaper(userDataDir, itemOrId, onProgress = null) {
  const resolvedUserData = resolveUserDataDir(userDataDir);
  const item =
    typeof itemOrId === 'string'
      ? (ONLINE_WALLPAPERS.find((w) => w.id === itemOrId) || readDownloadedManifest(resolvedUserData).find((w) => w.id === itemOrId))
      : itemOrId;

  if (!item || !item.id) {
    return {
      ok: false,
      cached: false,
      filePath: null,
      fallbackShaderId: 'aurora-borealis',
      error: 'Unbekanntes Online-Wallpaper.'
    };
  }

  const isImg = item.type === 'online-image';
  const cacheDir = ensureDir(getCacheWallpapersDir(resolvedUserData));
  const safeBase = sanitizeId(item.id);
  const extFromUrl = isImg
    ? ((String(item.imageUrl || item.videoUrl || '').match(/\.(png|webp|jpeg|jpg)(?:$|\?)/i) || [])[1] || 'jpg').toLowerCase()
    : 'mp4';
  const destPath = path.join(cacheDir, `${safeBase}.${extFromUrl}`);

  const existingCached = fs.existsSync(destPath) && fs.statSync(destPath).size > 4096
    ? destPath
    : getCachedFilePath(resolvedUserData, item.id);
  if (existingCached) {
    saveDownloadedItem(resolvedUserData, item, existingCached);
    if (typeof onProgress === 'function') {
      try {
        const size = fs.statSync(existingCached).size;
        onProgress({ id: item.id, downloadedBytes: size, totalBytes: size, percent: 100 });
      } catch {}
    }
    return {
      ok: true,
      cached: true,
      filePath: existingCached,
      fallbackShaderId: item.fallbackShaderId || 'aurora-borealis',
      item: { ...item, cached: true, filePath: existingCached }
    };
  }

  const candidateUrls = [];
  if (item.imageUrl && isImg) candidateUrls.push(item.imageUrl);
  if (item.videoUrl && !candidateUrls.includes(item.videoUrl)) candidateUrls.push(item.videoUrl);
  if (Array.isArray(item.fallbackUrls)) {
    for (const u of item.fallbackUrls) {
      if (u && !candidateUrls.includes(u)) candidateUrls.push(u);
    }
  }

  if (candidateUrls.length === 0) {
    return {
      ok: false,
      cached: false,
      filePath: null,
      fallbackShaderId: item.fallbackShaderId || 'aurora-borealis',
      error: 'Keine Medien-URL hinterlegt.',
      item
    };
  }

  let lastError = 'Download fehlgeschlagen.';

  for (const candidateUrl of candidateUrls) {
    try {
      const res = await downloadSingleUrl(candidateUrl, destPath, {
        maxRedirects: 6,
        timeoutMs: 30000,
        onProgress,
        itemId: item.id
      });
      saveDownloadedItem(resolvedUserData, item, res.filePath);
      return {
        ok: true,
        cached: false,
        filePath: res.filePath,
        sizeBytes: res.sizeBytes,
        fallbackShaderId: item.fallbackShaderId || 'aurora-borealis',
        item: { ...item, cached: true, filePath: res.filePath }
      };
    } catch (err) {
      lastError = err && err.message ? err.message : String(err);
    }
  }

  return {
    ok: false,
    cached: false,
    filePath: null,
    fallbackShaderId: item.fallbackShaderId || 'aurora-borealis',
    error: lastError,
    item
  };
}

function clearWallpaperCache(userDataDir) {
  const cacheDir = getCacheWallpapersDir(resolveUserDataDir(userDataDir));
  if (!fs.existsSync(cacheDir)) return { ok: true, removedFiles: 0, freedBytes: 0 };
  let removedFiles = 0;
  let freedBytes = 0;
  try {
    for (const name of fs.readdirSync(cacheDir)) {
      const fullPath = path.join(cacheDir, name);
      try {
        const st = fs.statSync(fullPath);
        if (st.isFile()) {
          freedBytes += st.size;
          fs.unlinkSync(fullPath);
          removedFiles++;
        }
      } catch {}
    }
  } catch (err) {
    return { ok: false, removedFiles, freedBytes, error: err.message };
  }
  return { ok: true, removedFiles, freedBytes };
}

function getWallpaperCatalog(userDataDir) {
  const resolvedUserData = resolveUserDataDir(userDataDir);
  const shaders = BUILT_IN_SHADERS.map((item) => ({
    ...item,
    cached: true,
    filePath: null
  }));

  const online = ONLINE_WALLPAPERS.map((item) => {
    const cachedPath = getCachedFilePath(resolvedUserData, item.id);
    return {
      ...item,
      cached: !!cachedPath,
      filePath: cachedPath
    };
  });

  const downloadedExtra = readDownloadedManifest(resolvedUserData).filter(
    (d) => !online.some((o) => o.id === d.id)
  );
  const custom = listCustomWallpapers(resolvedUserData);
  return [...downloadedExtra, ...online, ...shaders, ...custom];
}

function getWallpaperById(userDataDir, id) {
  if (!id) return null;
  const raw = String(id).trim();
  const bare = raw.replace(/^shader-/, '');
  const catalog = getWallpaperCatalog(userDataDir);
  return catalog.find((item) =>
    item.id === raw ||
    (item.shaderId && (item.shaderId === raw || item.shaderId === bare)) ||
    item.id === `shader-${bare}`
  ) || null;
}

module.exports = {
  WALLPAPER_CATEGORIES,
  SUPPORTED_EXTENSIONS,
  SUPPORTED_VIDEO_EXTENSIONS,
  SUPPORTED_IMAGE_EXTENSIONS,
  BUILT_IN_SHADERS,
  ONLINE_WALLPAPERS,
  browseOnlineWallpapers,
  getDefaultUserDataDir,
  getWallpapersDir,
  getCustomWallpapersDir,
  getCacheWallpapersDir,
  importCustomWallpaper,
  listCustomWallpapers,
  deleteCustomWallpaper,
  downloadOnlineWallpaper,
  clearWallpaperCache,
  getWallpaperCatalog,
  getWallpaperById
};
