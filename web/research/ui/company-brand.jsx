import React from 'react';
import spotify from './logos/spotify.svg';
import netflix from './logos/netflix.svg';
import nvidia from './logos/nvidia.svg';

// Simple Icons (CC0), kept locally. The rest use an explicit lettermark.
const BRANDS = {
  SPOT: { logo: spotify, name: 'Spotify Technology', color: '#18a957', ink: '#08783a' },
  NFLX: { logo: netflix, name: 'Netflix', color: '#e50914', ink: '#b70c18' },
  NVDA: { logo: nvidia, name: 'NVIDIA Corporation', color: '#76b900', ink: '#507e08' },
  BTC: { name: 'Bitcoin', color: '#bf760b', ink: '#925905' }, ETH: { name: 'Ethereum', color: '#737eb4', ink: '#59669a' },
  AAPL: { color: '#55585e', ink: '#45484e' }, TSLA: { color: '#d22c35', ink: '#bd202c' },
  MSFT: { color: '#1676b8', ink: '#0868a8' }, AMZN: { color: '#b97510', ink: '#925b0a' },
};

export function companyBrand(symbol) { return BRANDS[symbol] || { color: '#5a7970', ink: '#375f52' }; }
export function brandStyle(symbol) {
  const brand = companyBrand(symbol);
  return { '--company-color': brand.color, '--company-ink': brand.ink };
}
export function CompanyLogo({ symbol, name }) {
  const brand = companyBrand(symbol);
  return <span className={`company-logo company-logo-${symbol}`} aria-hidden="true" style={brandStyle(symbol)}>
    {brand.logo ? <img src={brand.logo} alt="" /> : <span>{symbol === 'BTC' ? '₿' : (name || symbol).slice(0, 1)}</span>}
  </span>;
}
