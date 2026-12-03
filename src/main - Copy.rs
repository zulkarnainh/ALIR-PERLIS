use axum::{routing::get, Json, Router};
use serde::Serialize;
use tower_http::services::ServeDir;

#[derive(Serialize)]
struct PerlisLiveStatus {
    location: String,
    kangar_rain_mm: f64,
    kuala_perlis_tide_m: f64,
    alert_level: String,
}

async fn get_perlis_live() -> Json<PerlisLiveStatus> {
    let client = reqwest::Client::new();

    // 1. Fetch hourly precipitation for Kangar, Perlis
    let rain_url = "https://api.open-meteo.com/v1/forecast?latitude=6.44&longitude=100.20&hourly=precipitation&forecast_days=1&timezone=auto";
    let rain_mm = match client.get(rain_url).send().await {
        Ok(resp) => match resp.json::<serde_json::Value>().await {
            Ok(json) => json["hourly"]["precipitation"][0].as_f64().unwrap_or(0.0),
            Err(_) => 0.0,
        },
        Err(_) => 0.0,
    };

    // 2. Fetch sea level height (including tides) off Kuala Perlis
    let tide_url = "https://marine-api.open-meteo.com/v1/marine?latitude=6.40&longitude=100.13&hourly=sea_level_height_msl&forecast_days=1&timezone=auto";
    let tide_m = match client.get(tide_url).send().await {
        Ok(resp) => match resp.json::<serde_json::Value>().await {
            Ok(json) => json["hourly"]["sea_level_height_msl"][0].as_f64().unwrap_or(0.0),
            Err(_) => 0.0,
        },
        Err(_) => 0.0,
    };

    // Simple screening logic for Perlis tide-lock + heavy rain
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

#[tokio::main]
async fn main() {
    let app = Router::new()
        .route("/api/perlis/live", get(get_perlis_live))
        .fallback_service(ServeDir::new("public"));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:8080")
        .await
        .unwrap();
    println!("ALIR-PERLIS running at http://127.0.0.1:8080");
    axum::serve(listener, app).await.unwrap();
}