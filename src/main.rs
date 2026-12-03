use axum::{
    extract::Query,
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use tower_http::services::ServeDir;

#[derive(Serialize)]
struct PerlisLiveStatus {
    location: String,
    kangar_rain_mm: f64,
    kuala_perlis_tide_m: f64,
    alert_level: String,
}

#[derive(Deserialize)]
struct SimParams {
    rain_mm_hr: Option<f64>,
    tide_m: Option<f64>,
    duration_hrs: Option<f64>,
}

#[derive(Serialize)]
struct FloodCell {
    lon: f64,
    lat: f64,
    depth_m: f64,
}

#[derive(Serialize)]
struct SimResult {
    peak_depth_m: f64,
    flooded_cells: usize,
    total_cells: usize,
    geojson: serde_json::Value,
}

async fn get_perlis_live() -> Json<PerlisLiveStatus> {
    let client = reqwest::Client::new();

    let rain_url = "https://api.open-meteo.com/v1/forecast?latitude=6.44&longitude=100.20&hourly=precipitation&forecast_days=1&timezone=auto";
    let rain_mm = match client.get(rain_url).send().await {
        Ok(resp) => match resp.json::<serde_json::Value>().await {
            Ok(json) => json["hourly"]["precipitation"][0].as_f64().unwrap_or(0.0),
            Err(_) => 0.0,
        },
        Err(_) => 0.0,
    };

    let tide_url = "https://marine-api.open-meteo.com/v1/marine?latitude=6.40&longitude=100.13&hourly=sea_level_height_msl&forecast_days=1&timezone=auto";
    let tide_m = match client.get(tide_url).send().await {
        Ok(resp) => match resp.json::<serde_json::Value>().await {
            Ok(json) => json["hourly"]["sea_level_height_msl"][0].as_f64().unwrap_or(0.0),
            Err(_) => 0.0,
        },
        Err(_) => 0.0,
    };

    let alert_level = if rain_mm > 15.0 && tide_m > 1.2 {
        "DANGER (Heavy Rain + High Tide)".to_string()
    } else if rain_mm > 5.0 || tide_m > 1.2 {
        "ALERT (Monitor Drainage)".to_string()
    } else {
        "NORMAL".to_string()
    };

    Json(PerlisLiveStatus {
        location: "Sungai Perlis Basin (Kangar - Kuala Perlis)".to_string(),
        kangar_rain_mm: rain_mm,
        kuala_perlis_tide_m: tide_m,
        alert_level,
    })
}

// 2D Shallow-Water Grid Simulation over Sungai Perlis Basin
async fn run_simulation(Query(params): Query<SimParams>) -> Json<SimResult> {
    let rain_mm_hr = params.rain_mm_hr.unwrap_or(60.0); // Default heavy monsoon rain
    let tide_m = params.tide_m.unwrap_or(1.5);          // Default high tide at Kuala Perlis
    let duration_hrs = params.duration_hrs.unwrap_or(3.0);

    // Bounding box covering Kuala Perlis, Kangar, Arau, and southern Padang Besar
    let min_lon = 100.12;
    let max_lon = 100.30;
    let min_lat = 6.38;
    let max_lat = 6.54;

    let nx = 48usize;
    let ny = 48usize;
    let dx = (max_lon - min_lon) / nx as f64;
    let dy = (max_lat - min_lat) / ny as f64;

    // 1. Generate synthetic terrain elevation (z) reflecting Perlis topography:
    // High hills in NW (Nakawan range), flat low floodplain in Kangar/Arau, coastal outlet in SW
    let mut z = vec![vec![0.0; nx]; ny];
    let mut h = vec![vec![0.0; nx]; ny]; // water depth

    for j in 0..ny {
        for i in 0..nx {
            let u = i as f64 / nx as f64; // 0 (West/Coast) -> 1 (East/Inland)
            let v = j as f64 / ny as f64; // 0 (South) -> 1 (North)

            // Base slope from northeast hills down to southwest coast
            let base_elev = (u * 8.0) + (v * 12.0);
            // Nakawan ridge in NW
            let nw_hill = if u < 0.35 && v > 0.45 { 25.0 * (v - 0.45) } else { 0.0 };
            // Carve Sungai Perlis & Sungai Arau river valleys
            let river_dist = ((u - 0.42).powi(2) + (v * 0.2).powi(2)).sqrt();
            let valley = -3.2 * (-river_dist * 18.0).exp();

            z[j][i] = (base_elev + nw_hill + valley).max(0.1);
            // Add rainfall input (converted from mm to meters, minus 20% soil infiltration)
            h[j][i] = ((rain_mm_hr * duration_hrs) / 1000.0) * 0.80;
        }
    }

    // 2. Iterative 2D diffusive shallow-water routing (80 steps)
    let steps = 80;
    for _ in 0..steps {
        let mut dh = vec![vec![0.0; nx]; ny];
        for j in 1..(ny - 1) {
            for i in 1..(nx - 1) {
                let w_curr = z[j][i] + h[j][i];
                let neighbors = [(j - 1, i), (j + 1, i), (j, i - 1), (j, i + 1)];

                for (nj, ni) in neighbors {
                    let w_next = z[nj][ni] + h[nj][ni];
                    if w_curr > w_next && h[j][i] > 0.001 {
                        let flow = 0.20 * (w_curr - w_next).min(h[j][i]);
                        dh[j][i] -= flow;
                        dh[nj][ni] += flow;
                    }
                }
            }
        }
        for j in 1..(ny - 1) {
            for i in 1..(nx - 1) {
                h[j][i] = (h[j][i] + dh[j][i]).max(0.0);
            }
        }
        // Coastal boundary condition (Kuala Perlis tide-lock on West edge)
        for j in 0..ny {
            if z[j][0] < tide_m {
                h[j][0] = (tide_m - z[j][0]).max(h[j][0]);
            }
        }
    }

    // 3. Convert cells with > 8cm flood depth into GeoJSON polygons for MapLibre
    let mut features = Vec::new();
    let mut peak_depth = 0.0f64;

    for j in 0..ny {
        for i in 0..nx {
            let depth = h[j][i];
            if depth > peak_depth {
                peak_depth = depth;
            }
            if depth >= 0.08 {
                let lon0 = min_lon + i as f64 * dx;
                let lon1 = lon0 + dx;
                let lat0 = min_lat + j as f64 * dy;
                let lat1 = lat0 + dy;

                features.push(serde_json::json!({
                    "type": "Feature",
                    "properties": { "depth": (depth * 100.0).round() / 100.0 },
                    "geometry": {
                        "type": "Polygon",
                        "coordinates": [[
                            [lon0, lat0],
                            [lon1, lat0],
                            [lon1, lat1],
                            [lon0, lat1],
                            [lon0, lat0]
                        ]]
                    }
                }));
            }
        }
    }

    Json(SimResult {
        peak_depth_m: (peak_depth * 100.0).round() / 100.0,
        flooded_cells: features.len(),
        total_cells: nx * ny,
        geojson: serde_json::json!({
            "type": "FeatureCollection",
            "features": features
        }),
    })
}

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/api/perlis/live", get(get_perlis_live))
        .route("/api/perlis/simulate", get(run_simulation))
        .fallback_service(ServeDir::new("public"));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();
    println!("ALIR-PERLIS 3D Studio running at http://127.0.0.1:8080");
    axum::serve(listener, app).await.unwrap();
}