'use strict';
// Plain-word explanations behind every "?" button: [title, what it means, which way is better].

const HELP = {
  closest: ['Closest AP', 'An AP (access point) is the box that sends out Wi-Fi, usually your router. This is the one with the strongest signal here. The distance is a guess from signal strength, and walls make it look farther away.', 'Signal is a minus number. Closer to 0 is better, so −42 beats −80.'],
  widest: ['Strongest bandwidth', 'The network with the widest channel. Think of width as lanes on a road: more lanes can carry more data at once.', 'Wider is better, as long as the signal is good too.'],
  best: ['Fastest expected', 'The network most likely to be fastest from where you are. The score adds up signal, width, crowding and security.', 'Higher is better, up to 100.'],
  active: ['Active connection', 'The Wi-Fi this PC is using now. Link is the speed between this PC and the router, not your internet speed.', 'Higher link speed is better. Lower ping, jitter and loss are better.'],

  channels: ['Channel chart', 'Each hump is one access point. Its height shows how strong the signal is here, and its width shows how much of the airwaves it uses. Networks whose humps overlap have to take turns, which slows both down.', 'Joining a network: taller is better. Picking a channel for your own router: emptier is better, and ▲ marks the emptiest.'],
  'band-2.4': ['2.4 GHz', 'The oldest band. It reaches far and goes through walls well, but it is slow and usually crowded. The numbers along the bottom are channels.', 'Use it for range, not speed.'],
  'band-5': ['5 GHz', 'Faster and less crowded than 2.4 GHz, but walls weaken it more. The numbers along the bottom are channels.', 'Usually the best choice when the signal is good.'],
  'band-6': ['6 GHz', 'The newest, fastest and quietest band, with the shortest range. Only Wi-Fi 6E and Wi-Fi 7 devices can use it.', 'Best choice when you are close to the router.'],
  radar: ['Radar', 'You are in the middle, and each dot is one access point. How far out it sits is its estimated distance. Your Wi-Fi card cannot sense direction, so dots are only spread around to keep them apart. The real one could be anywhere on that ring.', 'Closer to the middle means a stronger signal.'],

  ssid: ['Network', 'The Wi-Fi name (SSID). One name can come from several access points, so click a row to see each of them.', ''],
  score: ['Score', 'An overall grade from signal, band, width, speed, crowding and security. Hover over a score to see how it adds up.', 'Higher is better, up to 100.'],
  security: ['Security', 'How the network protects your traffic. ⚠ marks open networks and outdated protection.', 'WPA3 is best and WPA2 is fine. Avoid WEP and Open.'],
  mac: ['BSSID', 'The unique hardware address of one access point.', ''],
  vendor: ['Vendor', 'Who made the access point, looked up from its address. A ~ means it is a likely match, not a certain one.', ''],
  rssi: ['Signal', 'How loudly this PC hears the access point, in dBm. The percentage is the same thing on a simpler scale.', 'Closer to 0 is better: −50 is excellent, −60 good, −70 fair, −80 weak.'],
  distance: ['Estimated distance', 'A guess based on how much the signal faded. Walls and furniture make it look farther away than it is.', 'Lower is better, because closer means a stronger signal.'],
  channel: ['Channel', 'The slice of airwaves in use: channel number, then band. Click a row for the exact frequency.', 'A higher number is not better. What matters is how few neighbors share it.'],
  width: ['Width', 'How wide the channel is. Wider channels carry more data but overlap more neighbors.', 'Higher is faster, if the signal is good.'],
  standard: ['Standard', 'The Wi-Fi generation of the access point.', 'Higher is newer and faster: Wi-Fi 7 beats 6, which beats 5.'],
  streams: ['MIMO', 'How many antennas the access point can use at once. 2×2 means two data streams side by side.', 'Higher is better. Most phones and laptops use two.'],
  phy: ['Max PHY', 'The top speed of the radio link on paper, in Mbps. You never reach it in practice, and it is not your internet speed.', 'Higher is better.'],
  rate: ['Estimated rate', 'A rough guess at the real speed, in Mbps, for one device here with this signal and crowding. It is not a measurement.', 'Higher is better.'],
  aps: ['Neighbors', 'Other access points competing with this one. The first number shares its exact channel, and the second partly overlaps it.', 'Lower is better. 0 / 0 means no competition.'],
  load: ['Load', 'How busy the channel is, then how many devices are connected, as reported by the access point. — means it does not say.', 'Lower is better.'],

  center: ['Center', 'The exact middle of the airwaves this access point uses.', ''],
  mcs: ['Top MCS', 'The densest way of packing data the access point supports. It only works with a strong signal.', 'Higher is faster. Wi-Fi 5 tops out at 9, Wi-Fi 6 at 11 and Wi-Fi 7 at 13.'],
  devices: ['Devices', 'How many phones, laptops and other devices are connected to this access point right now.', 'Fewer is better, because they share the speed.'],
  color: ['BSS color', 'A number Wi-Fi 6 uses to tell its own traffic from a neighbor’s on the same channel.', 'Just a label. No number is better than another.'],
  beacon: ['Beacon', 'How often the access point announces itself.', 'About 102 ms is normal.'],
  roaming: ['Roaming', 'Features that help devices switch smoothly between access points as you move around.', 'More is better in a home or office with several access points.'],
  mlo: ['Multi-link', 'A Wi-Fi 7 feature that uses several bands at once for more speed and less delay.', 'Having it is better.'],

  adapter: ['Adapter', 'The Wi-Fi hardware in this PC and its network settings. Gateway is your router, and DNS servers look up website names.', ''],
  spark: ['Signal history', 'Your connection’s signal over the last 30 samples, about one per second.', 'Higher is better, and a flat line means a steady connection.'],
  ping: ['Ping', 'The round trip time for a tiny message. Gateway is your own router, and 1.1.1.1 is a server on the internet. If only 1.1.1.1 is slow, your Wi-Fi is not the problem.', 'Lower is better. Under 30 ms feels instant.'],
  jitter: ['Jitter', 'How much the ping jumps around from one message to the next. High jitter causes choppy calls and lag spikes.', 'Lower is better. Under 10 ms is good.'],
  loss: ['Loss', 'The share of messages that never came back.', 'Lower is better. It should be 0%.'],
  speed: ['Internet speed', 'Downloads and uploads test data to measure your real internet speed. Mbps is megabits per second.', 'Higher is better. HD video needs about 5 Mbps, and 4K about 25.'],
};

/** Which topic explains each line of a network's details. */
const FACT_HELP = {
  Signal: 'rssi', Center: 'center', 'Top MCS': 'mcs', 'Max PHY rate': 'phy', 'Est. rate': 'rate', 'Channel in use': 'load', Devices: 'devices',
  'BSS color': 'color', 'Beacon every': 'beacon', Roaming: 'roaming', 'Multi-link (Wi-Fi 7)': 'mlo',
};

/** Describes a signal level in one word. */
function rating(rssi) {
  if (rssi >= -50) return 'excellent';
  if (rssi >= -60) return 'good';
  if (rssi >= -70) return 'fair';
  return rssi >= -80 ? 'weak' : 'very weak';
}

/** Turns a button into a "?" that explains one topic on hover, focus or tap. */
function bindHelp(button, topic) {
  const [title, text, better] = HELP[topic];
  const content = () => [title, [], text, better];
  button.className = 'help';
  button.type = 'button';
  button.textContent = '?';
  button.setAttribute('aria-label', `What is ${title}? ${text} ${better}`);
  const show = () => showTipBeside(button, ...content());
  button.addEventListener('pointerenter', show);
  button.addEventListener('focus', show);
  button.addEventListener('pointerleave', hideTip);
  button.addEventListener('blur', hideTip);
  button.addEventListener('click', (e) => {
    e.stopPropagation(); // the row underneath would open or close
    show();
  });
  return button;
}

const helpFor = (topic) => bindHelp(el('button'), topic);
