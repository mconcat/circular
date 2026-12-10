// Copyright The OpenTelemetry Authors
// SPDX-License-Identifier: Apache-2.0

import { randomUUID } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";

function usd(units, nanos) {
  return { currencyCode: "USD", units, nanos };
}

const catalog = [
  {
    id: "OLJCESPC7Z",
    name: "National Park Foundation Explorascope",
    description: "The National Park Foundation's (NPF) Explorascope 60AZ is a manual alt-azimuth, refractor telescope perfect for celestial viewing on the go. The NPF Explorascope 60 can view the planets, moon, star clusters and brighter deep sky objects like the Orion Nebula and Andromeda Galaxy.",
    priceUsd: usd(101, 960_000_000),
    categories: ["telescopes"],
  },
  {
    id: "66VCHSJNUP",
    name: "Starsense Explorer Refractor Telescope",
    description: "The first telescope that uses your smartphone to analyze the night sky and calculate its position in real time. StarSense Explorer is ideal for beginners thanks to the app's user-friendly interface and detailed tutorials. It's like having your own personal tour guide of the night sky",
    priceUsd: usd(349, 950_000_000),
    categories: ["telescopes"],
  },
  {
    id: "1YMWWN1N4O",
    name: "Eclipsmart Travel Refractor Telescope",
    description: "Dedicated white-light solar scope for the observer on the go. The 50mm refracting solar scope uses Solar Safe, ISO compliant, full-aperture glass filter material to ensure the safest view of solar events.  The kit comes complete with everything you need, including the dedicated travel solar scope, a Solar Safe finderscope, tripod, a high quality 20mm (18x) Kellner eyepiece and a nylon backpack to carry everything in.  This Travel Solar Scope makes it easy to share the Sun as well as partial and total solar eclipses with the whole family and offers much higher magnifications than you would otherwise get using handheld solar viewers or binoculars.",
    priceUsd: usd(129, 950_000_000),
    categories: ["telescopes", "travel"],
  },
  {
    id: "L9ECAV7KIM",
    name: "Lens Cleaning Kit",
    description: "Wipe away dust, dirt, fingerprints and other particles on your lenses to see clearly with the Lens Cleaning Kit. This cleaning kit works on all glass and optical surfaces, including telescopes, binoculars, spotting scopes, monoculars, microscopes, and even your camera lenses, computer screens, and mobile devices.  The kit comes complete with a retractable lens brush to remove dust particles and dirt and two options to clean smudges and fingerprints off of your optics, pre-moistened lens wipes and a bottled lens cleaning fluid with soft cloth.",
    priceUsd: usd(21, 950_000_000),
    categories: ["accessories"],
  },
  {
    id: "2ZYFJ3GM2N",
    name: "Roof Binoculars",
    description: "This versatile, all-around binocular is a great choice for the trail, the stadium, the arena, or just about anywhere you want a close-up view of the action without sacrificing brightness or detail. It's an especially great companion for nature observation and bird watching, with ED glass that helps you spot the subtlest field markings and a close focus of just 6.5 feet.",
    priceUsd: usd(209, 950_000_000),
    categories: ["binoculars"],
  },
  {
    id: "0PUK6V6EV0",
    name: "Solar System Color Imager",
    description: "You have your new telescope and have observed Saturn and Jupiter. Now you're ready to take the next step and start imaging them. But where do you begin? The NexImage 10 Solar System Imager is the perfect solution.",
    priceUsd: usd(175, 0),
    categories: ["accessories", "telescopes"],
  },
  {
    id: "LS4PSXUNUM",
    name: "Red Flashlight",
    description: "This 3-in-1 device features a 3-mode red flashlight, a hand warmer, and a portable power bank for recharging your personal electronics on the go. Whether you use it to light the way at an astronomy star party, a night walk, or wildlife research, ThermoTorch 3 Astro Red's rugged, IPX4-rated design will withstand your everyday activities.",
    priceUsd: usd(57, 80_000_000),
    categories: ["accessories", "flashlights"],
  },
  {
    id: "9SIQT8TOJO",
    name: "Optical Tube Assembly",
    description: "Capturing impressive deep-sky astroimages is easier than ever with Rowe-Ackermann Schmidt Astrograph (RASA) V2, the perfect companion to today's top DSLR or astronomical CCD cameras. This fast, wide-field f/2.2 system allows for shorter exposure times compared to traditional f/10 astroimaging, without sacrificing resolution. Because shorter sub-exposure times are possible, your equatorial mount won't need to accurately track over extended periods. The short focal length also lessens equatorial tracking demands. In many cases, autoguiding will not be required.",
    priceUsd: usd(3599, 0),
    categories: ["accessories", "telescopes", "assembly"],
  },
  {
    id: "6E92ZMYYFZ",
    name: "Solar Filter",
    description: "Enhance your viewing experience with EclipSmart Solar Filter for 8\" telescopes. With two Velcro straps and four self-adhesive Velcro pads for added safety, you can be assured that the solar filter cannot be accidentally knocked off and will provide Solar Safe, ISO compliant viewing.",
    priceUsd: usd(69, 950_000_000),
    categories: ["accessories", "telescopes"],
  },
  {
    id: "HQTGWGPNH4",
    name: "The Comet Book",
    description: "A 16th-century treatise on comets, created anonymously in Flanders (now northern France) and now held at the Universitätsbibliothek Kassel. Commonly known as The Comet Book (or Kometenbuch in German), its full title translates as \"Comets and their General and Particular Meanings, According to Ptolomeé, Albumasar, Haly, Aliquind and other Astrologers\". The image is from https://publicdomainreview.org/collection/the-comet-book, made available by the Universitätsbibliothek Kassel under a CC-BY SA 4.0 license (https://creativecommons.org/licenses/by-sa/4.0/)",
    priceUsd: usd(0, 990_000_000),
    categories: ["books"],
  },
];

const productsById = new Map(catalog.map(product => [product.id, product]));
const unavailableIds = new Set([
  "OLJCESPC7Z",
]);

let catalogMaintenance = Promise.resolve();

function maintainCatalog() {
  catalogMaintenance = catalogMaintenance.then(() => delay(1000));
  return catalogMaintenance;
}

async function listProducts() {
  await maintainCatalog();
  return { code: 200, body: catalog };
}

function failure(code, error) {
  return { code, body: { error } };
}

function hasText(value) {
  return typeof value === "string" && value.trim().length > 0;
}

function getProduct({ id }) {
  if (!hasText(id)) return failure(400, "A product id is required.");
  if (unavailableIds.has(id)) return failure(500, `Product ${id} is unavailable.`);
  const product = productsById.get(id);
  if (!product) return failure(404, `Unknown product ${id}.`);
  return { code: 200, body: product };
}

function recommendations({ productIds }) {
  if (!Array.isArray(productIds) || !productIds.every(hasText)) {
    return failure(400, "productIds must be an array of product IDs.");
  }
  const others = catalog.filter(product => !productIds.includes(product.id));
  return { code: 200, body: others.slice(0, 4) };
}

function cartItems(carts, userId) {
  return Array.from(carts.get(userId) ?? [], ([productId, quantity]) => ({ productId, quantity }));
}

function withProduct(item) {
  return { ...item, product: productsById.get(item.productId) };
}

function getCart({ userId }, carts) {
  const items = cartItems(carts, userId).map(withProduct);
  return { code: 200, body: { userId, items } };
}

function addItem({ userId, productId, quantity }, carts) {
  if (!hasText(productId)) return failure(400, "A productId is required.");
  if (!Number.isInteger(quantity) || quantity <= 0) {
    return failure(400, "quantity must be a positive integer.");
  }
  if (!productsById.has(productId)) return failure(404, `Unknown product ${productId}.`);
  const cart = carts.get(userId) ?? new Map();
  const updated = (cart.get(productId) ?? 0) + quantity;
  if (updated > 2_147_483_647) return failure(400, "Cart quantity exceeds the int32 range.");
  cart.set(productId, updated);
  carts.set(userId, cart);
  return { code: 200, body: { userId, items: cartItems(carts, userId) } };
}

function emptyCart({ userId }, carts) {
  carts.delete(userId);
  return { code: 204, body: null };
}

function totalCost(items) {
  const billion = 1_000_000_000n;
  let nanos = 0n;
  for (const { item, cost } of items) {
    const price = BigInt(cost.units) * billion + BigInt(cost.nanos);
    nanos += price * BigInt(item.quantity);
  }
  return usd(Number(nanos / billion), Number(nanos % billion));
}

function checkout({ userId, address, userCurrency = "USD" }, carts) {
  if (userCurrency !== "USD") return failure(400, "The shop prices orders in USD.");
  if (address !== undefined && (!address || typeof address !== "object" || Array.isArray(address))) {
    return failure(400, "address must be an object.");
  }
  const items = cartItems(carts, userId).map(withProduct).map(item => ({ item, cost: item.product.priceUsd }));
  if (!items.length) return failure(400, "The cart is empty.");
  const orderId = randomUUID();
  const total = totalCost(items);
  carts.delete(orderId);
  return {
    code: 200,
    body: { orderId, shippingTrackingId: "", shippingCost: usd(0, 0), shippingAddress: address, items, total },
  };
}

const cartCalls = { cart: getCart, cart_add: addItem, cart_empty: emptyCart, checkout };

export async function handle(call, args = {}, carts) {
  if (!args || typeof args !== "object" || Array.isArray(args)) {
    return failure(400, "args must be an object.");
  }
  switch (call) {
    case "products": return listProducts();
    case "product": return getProduct(args);
    case "recommendations": return recommendations(args);
    default:
      if (typeof call !== "string" || !Object.hasOwn(cartCalls, call)) return failure(400, "Unknown shop call.");
      if (!hasText(args.userId)) return failure(400, "A userId is required.");
      return cartCalls[call](args, carts);
  }
}
